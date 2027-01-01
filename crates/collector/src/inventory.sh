# shellcheck shell=sh
# Prints what a computer is. It writes nothing and asks nothing. Each part starts with "@@ <name>". Its output follows
# with a space in front of each line, then its exit code the same way, then what it complained about after a "!".
export LC_ALL=C PATH="$PATH:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin"
exec 3>&1

has() { command -v "$1" >/dev/null 2>&1; }

# Ends a command after so many seconds. It ends a program, but not what a function here has started, so a function that
# calls a program that may hang needs another limit inside, which together take less than the 60 seconds of `run`.
limit() {
  patience=$1
  shift
  "$@" 3>&- &
  child=$!
  (
    sleep "$patience" &
    nap=$!
    trap 'kill "$nap"' TERM
    wait "$nap" && kill "$child"
  ) </dev/null >/dev/null 2>&1 3>&- &
  watch=$!
  wait "$child"
  code=$?
  kill "$watch" 2>/dev/null
  return "$code"
}

run() {
  printf '@@ %s\n' "$1"
  shift
  complaint=$({ { limit 60 "$@"; printf '\n%s\n' "$?"; } | sed 's/^/ /' >&3; } 2>&1)
  printf '%s\n' "$complaint" | head -n 3 | cut -c 1-300 | sed 's/^/!/'
}

# Fails while a package manager holds one of these lock files. Another user cannot open them, but Linux lists every lock
# with the number of its file.
unlocked() {
  for lock in "$@"; do
    number=$(stat -c %i "$lock" 2>/dev/null) || continue
    if grep -q ":$number " /proc/locks 2>/dev/null; then
      echo 'a package manager is at work' >&2
      return 1
    fi
  done
}

# Takes the name of the program and the field with the name of an image. It names each field that it reads, since the
# others, such as the environment, the command, the labels and the mounts, often hold secrets.
containers() {
  fields="{{.Name}}|{{$2}}|{{.Image}}|{{.State.Running}}|{{json .NetworkSettings.Ports}}"
  for _ in 1 2; do
    ids=$(limit 10 "$1" ps -aq --no-trunc) || return
    [ -n "$ids" ] || return 0
    # shellcheck disable=SC2086
    found=$(limit 10 "$1" container inspect --format "$fields" $ids)
    code=$?
    # One that went between the two commands makes the second fail.
    [ "$code" != 0 ] || break
  done
  printf '%s\n' "$found"
  return "$code"
}

# Another computer has docs of its own, so an engine that runs there gives nothing here. `DOCKER_HOST` and
# `DOCKER_CONTEXT` count in this answer.
docker_containers() {
  host=$(limit 10 docker context inspect --format '{{.Endpoints.docker.Host}}') || return
  case "$host" in
  unix:*) containers docker .Config.Image ;;
  '')
    echo 'docker does not say where it runs' >&2
    return 1
    ;;
  esac
}

# Podman on a Mac always calls its engine remote, since that runs in a virtual machine of its own.
podman_containers() {
  is_remote=$(limit 10 podman info --format '{{.Host.ServiceIsRemote}}') || return
  if [ "$is_remote" != false ]; then
    case "${CONTAINER_HOST:-}" in
    '' | unix:*) ;;
    *) return 0 ;;
    esac
    if [ -z "${CONTAINER_HOST:-}" ] || [ -n "${CONTAINER_CONNECTION:-}" ]; then
      fields='{{.Name}}|{{.IsMachine}}|{{.URI}}|{{.Default}}'
      connections=$(limit 10 podman system connection list --format "$fields") || return
      case "$(printf '%s\n' "$connections" | awk -F '|' -v name="${CONTAINER_CONNECTION:-}" '
        name == "" ? $4 == "true" : $1 == name { print ($2 == "true" || $3 ~ /^unix:/) ? "here" : "there" }
      ')" in
      here) ;;
      there) return 0 ;;
      *)
        echo 'podman does not say where it runs' >&2
        return 1
        ;;
      esac
    fi
  fi
  containers podman .ImageName
}

engines() {
  # On some systems `docker` is another name for Podman.
  if has docker && ! limit 10 docker --version 2>/dev/null | grep -qi podman; then run docker docker_containers; fi
  # The first use of Podman makes folders in the home of the user, so this looks for those first.
  if has podman && { [ "$(id -u)" = 0 ] || [ -d "$HOME/.local/share/containers" ]; }; then
    run podman podman_containers
  fi
}

linux_addresses() {
  if has ip; then ip -o addr show; elif has ifconfig; then ifconfig; fi
}

linux_computer() {
  for name in sys_vendor product_name product_version board_vendor board_name; do
    printf '%s=%s\n' "$name" "$(cat "/sys/class/dmi/id/$name" 2>/dev/null)"
  done
  [ ! -r /proc/device-tree/model ] || printf 'board=%s\n' "$(tr -d '\0' </proc/device-tree/model)"
}

linux_cpu() {
  grep -E '^(processor|model name)[[:space:]]*:' /proc/cpuinfo || return
  ! has lscpu || lscpu | grep '^ *Model name'
  return 0
}

linux_disks() {
  for disk in /sys/block/*; do
    case "${disk##*/}" in
    nvme*c*n* | sr*) continue ;;
    nvme*) ;;
    # Loop devices, RAID, volumes and network disks.
    *) case "$(readlink "$disk")" in */virtual/*) continue ;; esac ;;
    esac
    [ -r "$disk/size" ] || continue
    printf '%s|%s|%s\n' "${disk##*/}" "$(cat "$disk/size")" \
      "$(cat "$disk/device/model" 2>/dev/null || cat "$disk/device/name" 2>/dev/null)"
  done
}

linux_gpus() {
  if has lspci; then
    lspci -mm | grep -E '"(VGA compatible|3D|Display) controller"' || return 0
  elif has nvidia-smi; then
    names=$(limit 50 nvidia-smi --query-gpu=name --format=csv,noheader) || return
    printf '%s\n' "$names" | sed -n 's/^./name &/p'
  else
    for device in /sys/class/drm/card[0-9] /sys/class/drm/card[0-9][0-9]; do
      [ ! -r "$device/device/vendor" ] ||
        printf 'id %s %s\n' "$(cat "$device/device/vendor")" "$(cat "$device/device/device")"
    done
  fi
}

linux_memory() {
  grep '^MemTotal:' /proc/meminfo || return
  blocks=/sys/devices/system/memory
  [ ! -r "$blocks/block_size_bytes" ] ||
    printf 'blocks %s %s\n' "$(cat "$blocks/block_size_bytes")" "$(cat "$blocks"/memory[0-9]*/state | grep -c '^online')"
}

# Only the user that runs a program, and root, may see which one holds a socket. `comm` is its name alone, with none of
# what it was started with.
linux_ports() {
  if [ ! -r /proc/net/tcp ]; then
    echo 'cannot read /proc/net/tcp' >&2
    return 1
  fi
  # 0A is a TCP port that listens, and 07 a UDP port that is tied to no other computer.
  for table in tcp tcp6 udp udp6; do
    [ ! -r "/proc/net/$table" ] ||
      awk -v table="$table" '$4 == "0A" || $4 == "07" { print table, $2, $10 }' "/proc/net/$table"
  done
  echo "range $(cat /proc/sys/net/ipv4/ip_local_port_range)"
  # shellcheck disable=SC2010
  ls -l /proc/[0-9]*/fd 2>/dev/null | awk '
    /^\/proc\// { split($0, path, "/") }
    / socket:\[/ { gsub(/.*\[|\].*/, ""); print "holds", path[3], $0 }
  '
  grep -H . /proc/[0-9]*/comm 2>/dev/null | sed 's/^/named /'
}

linux_route() {
  if has ip; then ip route show default; elif has route; then route -n; fi
}

# apt keeps a list of the packages that nobody asked for by name. Asking apt itself would write its cache as root.
linux_apt() {
  unlocked /var/lib/dpkg/lock /var/lib/dpkg/lock-frontend || return
  if dpkg-query -W -f '${db:Status-Abbrev}\n' | grep -q '^.[HU]'; then
    echo 'an update of dpkg stopped half way' >&2
    return 1
  fi
  echo "native|$(dpkg --print-architecture)"
  dpkg-query -W -f '${db:Status-Abbrev}|${Package}|${Architecture}|${Version}\n' || return
  if has apt-get; then
    echo marked
    [ ! -r /var/lib/apt/extended_states ] || awk '
      /^Package:/ { name = $2 }
      /^Architecture:/ { arch = $2 }
      /^Auto-Installed: 1/ { print "auto|" name "|" arch }
    ' /var/lib/apt/extended_states || return
  fi
  unlocked /var/lib/dpkg/lock /var/lib/dpkg/lock-frontend
}

linux_apk() {
  database=/lib/apk/db
  [ -r "$database/installed" ] || database=/usr/lib/apk/db
  unlocked "$database/lock" || return
  grep '^[PV]:' "$database/installed" || return
  sed 's/^/world /' /etc/apk/world || return
  unlocked "$database/lock"
}

linux_flatpak() {
  for kind in app runtime; do
    # A pipe would hide that this failed, and then every package would look removed.
    rows=$(limit 25 flatpak list "--$kind" --columns=name,version,branch) || return
    printf '%s\n' "$rows" | sed -n "s/^./$kind|&/p"
  done
}

linux_pacman() {
  database=$(pacman-conf DBPath 2>/dev/null || echo /var/lib/pacman/)
  if [ -e "$database/db.lck" ]; then
    echo 'a package manager is at work' >&2
    return 1
  fi
  pacman -Q || return
  rows=$(pacman -Qqe) || return
  printf '%s\n' "$rows" | sed -n 's/^./chosen &/p'
}

# This part never fails, so that the list has the same name while dnf is locked.
linux_dnf() {
  if [ -r /usr/lib/sysimage/libdnf5/packages.toml ] || [ -r /var/lib/dnf/history.sqlite ]; then echo yes; fi
}

# dnf says who asked for a package in a file, and an older one in a database. Asking dnf itself would write its log.
linux_rpm() {
  unlocked /var/lib/rpm/.rpm.lock /usr/lib/sysimage/rpm/.rpm.lock || return
  echo "native|$(uname -m)"
  rpm -qa --qf '%{NAME}|%{ARCH}|%{VERSION}-%{RELEASE}\n' || return
  if [ -r /usr/lib/sysimage/libdnf5/packages.toml ]; then
    sed -n 's/^"\(.*\)" = {reason = "\(.*\)"}$/reason|\1|\2/p' /usr/lib/sysimage/libdnf5/packages.toml || return
  elif [ -r /var/lib/dnf/history.sqlite ]; then
    python=/usr/libexec/platform-python
    [ -x "$python" ] || python=python3
    "$python" -c '
import sqlite3
def read(options):
    history = sqlite3.connect("file:/var/lib/dnf/history.sqlite?" + options, uri=True)
    return history.execute("SELECT name, arch, reason FROM trans_item JOIN rpm USING (item_id) ORDER BY id").fetchall()
try:
    rows = read("mode=ro")
except sqlite3.OperationalError:
    rows = read("mode=ro&immutable=1")
for name, arch, reason in rows:
    print("reason|%s.%s|%s" % (name, arch, reason))
' || return
  fi
  unlocked /var/lib/rpm/.rpm.lock /usr/lib/sysimage/rpm/.rpm.lock
}

linux() {
  if [ -r /etc/os-release ]; then run system cat /etc/os-release; else run system uname -s; fi
  run kernel uname -r
  run computer linux_computer
  run cpu linux_cpu
  run memory linux_memory
  run disks linux_disks
  run gpus linux_gpus
  run addresses linux_addresses
  run route linux_route
  run ports linux_ports
  [ ! -s /var/lib/dpkg/status ] || run apt linux_apt
  if [ -r /lib/apk/db/installed ] || [ -r /usr/lib/apk/db/installed ]; then run apk linux_apk; fi
  ! has flatpak || run flatpak linux_flatpak
  ! has pacman || run pacman linux_pacman
  if has rpm; then
    run dnf linux_dnf
    run rpm linux_rpm
  fi
  ! has snap || run snap snap list
  engines
}

# The name of an app is that of its folder. Reading its version asks the user nothing.
darwin_apps() {
  for app in /Applications/*.app /Applications/*/*.app "$HOME"/Applications/*.app; do
    [ -r "$app/Contents/Info.plist" ] || continue
    printf '%s\t%s\n' "$(basename "$app" .app)" \
      "$(defaults read "$app/Contents/Info" CFBundleShortVersionString 2>/dev/null)"
  done
}

# Homebrew keeps all of this in folders. Asking `brew` could update it and use the network. A package has a link in `opt`
# to the version in use, and a receipt that says who asked for it. An app has a link where its installer put it.
darwin_brew() {
  for link in "$1"/opt/*; do
    [ -d "$link" ] || continue
    keg=$(readlink "$link")
    version=${keg##*/}
    keg=${keg%/*}
    asked=no
    ! grep -q '"installed_on_request": *true' "$link/INSTALL_RECEIPT.json" 2>/dev/null || asked=yes
    printf 'formula\t%s\t%s\t%s\n' "${keg##*/}" "$version" "$asked"
  done
  for folder in "$1"/Caskroom/*/*/; do
    [ -d "$folder" ] || continue
    folder=${folder%/}
    cask=${folder%/*}
    app=
    for link in "$folder"/*.app; do
      if [ -e "$link" ] || [ -L "$link" ]; then app=$(basename "$link" .app); fi
    done
    printf 'cask\t%s\t%s\t%s\n' "${cask##*/}" "${folder##*/}" "$app"
  done
}

darwin_computer() {
  rows=$(limit 50 system_profiler SPHardwareDataType) || return
  printf '%s\n' "$rows" | grep -E '^ *Model (Name|Identifier):'
}

# The rest of this output holds the IDs of volumes.
darwin_disks() {
  rows=$(limit 50 diskutil info -all) || return
  printf '%s\n' "$rows" | grep -E '^\*|^ *(Device / Media Name|Disk Size|Protocol|Virtual|Whole):'
}

darwin_gpus() {
  rows=$(limit 50 system_profiler SPDisplaysDataType) || return
  printf '%s\n' "$rows" | grep -E '^ *Chipset Model:|^$'
}

# `netstat` lists every port, but may hide them all from a program that Apple did not sign. `lsof` lists the ports of
# this user and names their programs.
darwin_ports() {
  limit 15 netstat -anl -f inet || return
  limit 15 netstat -anl -f inet6 || return
  echo "range $(sysctl -n net.inet.ip.portrange.hifirst) $(sysctl -n net.inet.ip.portrange.hilast)"
  # It also fails when it finds nothing.
  rows=$(limit 15 lsof +c 0 -nP -iTCP -sTCP:LISTEN -iUDP -FcPnt 2>/dev/null) || [ "$?" != 143 ] || return 143
  printf '%s\n' "$rows" | sed -n 's/^./lsof &/p'
}

darwin_route() { route -n get default | grep '^ *interface:'; }

darwin() {
  run system sw_vers
  run kernel uname -r
  run computer darwin_computer
  run cpu sysctl -n machdep.cpu.brand_string hw.ncpu
  run memory sysctl -n hw.memsize
  run disks darwin_disks
  run gpus darwin_gpus
  run addresses ifconfig
  run route darwin_route
  run ports darwin_ports
  run apps darwin_apps
  for prefix in /opt/homebrew /usr/local; do
    if [ -d "$prefix/Cellar" ] || [ -d "$prefix/Caskroom" ]; then run "brew$prefix" darwin_brew "$prefix"; fi
  done
  engines
}

system=$(uname -s)
printf '@@ on %s\n' "$system"
case "$system" in
Linux) linux ;;
Darwin) darwin ;;
esac
printf '@@ end\n'
