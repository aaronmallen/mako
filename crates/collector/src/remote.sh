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

while :; do
  case "$system" in
  Linux) linux ;;
  Darwin) darwin ;;
  *) section "unsupported $system" ;;
  esac
  section gpu && gpus
  section end || exit
  sleep 2
done
