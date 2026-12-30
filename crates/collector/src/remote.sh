# shellcheck shell=sh
export LC_ALL=C
system=$(uname -s)
section() { printf '@@ %s\n' "$1"; }

gpus() {
  :
  #GPU
}

linux() {
  section uptime && cat /proc/uptime
  section stat && grep '^cpu' /proc/stat
  section memory && cat /proc/meminfo
  section load && cat /proc/loadavg
  section network && cat /proc/net/dev
  section diskio && cat /proc/diskstats 2>/dev/null
  section volumes
  df -PklT 2>/dev/null || df -PkT 2>/dev/null
  section temperature
  for sensor in /sys/class/hwmon/hwmon*; do
    [ -r "$sensor/name" ] || continue
    printf '%s %s\n' "$(cat "$sensor/name")" "$(cat "$sensor/temp1_input" 2>/dev/null)"
  done
  [ -r /sys/class/thermal/thermal_zone0/temp ] && printf 'zone %s\n' "$(cat /sys/class/thermal/thermal_zone0/temp)"
  [ "${processes:-}" = yes ] || return
  section pagesize && getconf PAGESIZE 2>/dev/null
  section users
  ps -eo pid=,user:32= 2>/dev/null || ps -o pid,user 2>/dev/null
  section processes && cat /proc/[0-9]*/stat 2>/dev/null
}

darwin() {
  section uptime && date +%s && sysctl -n kern.boottime
  section cpu && top -l 2 -n 0 -s 1 | grep '^CPU usage' | tail -n 1
  section memory && sysctl hw.memsize hw.ncpu vm.swapusage && vm_stat
  section load && sysctl -n vm.loadavg
  section network && netstat -ibn
  section diskio && ioreg -r -c IOBlockStorageDriver -d 1 -w 0 | grep -e '^+-o' -e '"Statistics"'
  section volumes && df -Pkl
  [ "${processes:-}" = yes ] || return
  section processes && ps -Aceo pid=,user=,pcpu=,rss=,comm=
}

all() {
  case "$system" in
  Linux) linux ;;
  Darwin) darwin ;;
  esac
  section gpu && gpus
}

# Marks each line of its input as text of the reading that the first argument names. A write of up to 512 bytes, or 4096
# on Linux, stays in one piece between the writes of others. So it sends as many whole lines at once as fit, and cuts a
# line that is longer: the next piece starts with a "+". It holds nothing back once a new section starts.
if command -v awk >/dev/null 2>&1; then
  case "$(awk -W version 2>&1 </dev/null)" in
  # Else it reads all of its input before it goes on.
  mawk*) interactive=yes ;;
  *) interactive= ;;
  esac
  label() {
    # shellcheck disable=SC2016
    awk ${interactive:+-W interactive} -v "word=$1" -v "limit=$limit" '
      function send() { if (held != "") { printf "%s", held; fflush() } held = "" }
      function add(mark, text) {
        text = word " " mark text "\n"
        if (length(held) + length(text) > limit) send()
        held = held text
      }
      BEGIN { room = limit - length(word) - 3 }
      /^@@ / { send() }
      {
        mark = "|"
        while (length($0) > room) { add(mark, substr($0, 1, room)); $0 = substr($0, room + 1); mark = "+" }
        add(mark, $0)
      }
      END { send() }'
  }
else
  label() {
    while IFS= read -r line || [ -n "$line" ]; do printf '%s |%s\n' "$1" "$line"; done
  }
fi
case "$system" in
Linux) limit=4096 ;;
*) limit=512 ;;
esac

# Runs in the background, so that the loop below goes on at once.
answer() {
  printf '%s <\n' "$1"
  "$1" | label "$1"
  printf '%s >\n' "$1"
}

# The only reader of the input, which it never leaves to a command. It reads nothing of the host itself. The shell has
# to know all of it before it says that it is ready: some read ahead, and would take a request for a part of the script.
serve() {
  printf '@@ ready %s\n' "$system"
  while read -r word rest; do
    case "$word $rest" in
    "read all") answer all </dev/null & ;;
    esac
  done
}
serve
