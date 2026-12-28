# shellcheck shell=sh
# Prints what a computer is. It writes nothing and asks nothing. Each part starts with "@@ <name>". Its output follows
# with a space in front of each line, then its exit code the same way, then what it complained about after a "!".
export LC_ALL=C PATH="$PATH:/usr/sbin:/sbin:/usr/local/bin:/opt/homebrew/bin"
exec 3>&1

has() { command -v "$1" >/dev/null 2>&1; }

# A command that hangs must not stop those after it.
limit() {
  "$@" 3>&- &
  child=$!
  (
    sleep 20 &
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
  complaint=$({ { limit "$@"; printf '\n%s\n' "$?"; } | sed 's/^/ /' >&3; } 2>&1)
  printf '%s\n' "$complaint" | head -n 3 | cut -c 1-300 | sed 's/^/!/'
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
    nvidia-smi --query-gpu=name --format=csv,noheader | sed 's/^/name /'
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

linux_route() {
  if has ip; then ip route show default; elif has route; then route -n; fi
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
}

darwin_computer() { system_profiler SPHardwareDataType | grep -E '^ *Model (Name|Identifier):'; }

# The rest of this output holds the IDs of volumes.
darwin_disks() {
  diskutil info -all | grep -E '^\*|^ *(Device / Media Name|Disk Size|Protocol|Virtual|Whole):'
}

darwin_gpus() { system_profiler SPDisplaysDataType | grep -E '^ *Chipset Model:|^$'; }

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
}

system=$(uname -s)
printf '@@ on %s\n' "$system"
case "$system" in
Linux) linux ;;
Darwin) darwin ;;
esac
printf '@@ end\n'
