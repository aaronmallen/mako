# shellcheck shell=sh
export LC_ALL=C
system=$(uname -s)
section() { printf '@@ %s\n' "$1"; }

gpus() {
  :
  #GPU
}

# A program that hangs ends after 30 seconds. The section says that what came before it is not whole.
if timeout 30 true 2>/dev/null; then
  within() {
    timeout 30 "$@" && return
    case $? in
    124 | 143) section late ;;
    *) return 1 ;;
    esac
  }
elif [ "$system" = Darwin ] && command -v perl >/dev/null 2>&1; then
  within() {
    perl -e 'alarm shift; exec @ARGV' 30 "$@" && return
    [ "$?" = 142 ] || return 1
    section late
  }
else
  within() { "$@"; }
fi

linux_quick() {
  section uptime && cat /proc/uptime
  section stat && grep '^cpu' /proc/stat
  section memory && cat /proc/meminfo
  section load && cat /proc/loadavg
  section network && cat /proc/net/dev
  section diskio && cat /proc/diskstats 2>/dev/null
}

# The shell reads the small files itself, and one program reads all those of the cores.
linux_heat() {
  section temperature
  set --
  for sensor in /sys/class/hwmon/hwmon*; do
    name='' heat=''
    [ -r "$sensor/name" ] && read -r name <"$sensor/name"
    [ -r "$sensor/temp1_input" ] && read -r heat <"$sensor/temp1_input"
    printf '%s %s\n' "$name" "$heat"
    [ "$name" = coretemp ] && set -- "$@" "$sensor"/temp*_input "$sensor"/temp*_label
  done
  heat=''
  [ -r /sys/class/thermal/thermal_zone0/temp ] && read -r heat </sys/class/thermal/thermal_zone0/temp
  printf 'zone %s\n' "$heat"
  [ $# -gt 0 ] || return
  section cores
  grep -H . "$@" /sys/devices/system/cpu/cpu[0-9]*/topology/core_id \
    /sys/devices/system/cpu/cpu[0-9]*/topology/physical_package_id 2>/dev/null
}

linux_slow() {
  section volumes
  within df -PklT 2>/dev/null || within df -PkT 2>/dev/null
  linux_heat
  [ "${processes:-}" = yes ] || return
  section pagesize && getconf PAGESIZE 2>/dev/null
  section users
  within ps -eo pid=,user:32= 2>/dev/null || within ps -o pid,user 2>/dev/null
  # A name can hold line breaks. The space keeps each of its lines from passing for the start of a section.
  section processes && cat /proc/[0-9]*/stat 2>/dev/null | sed 's/^/ /'
}

darwin_quick() {
  section uptime && date +%s && within sysctl -n kern.boottime
  section memory && within sysctl hw.memsize hw.ncpu vm.swapusage && within vm_stat
  section load && within sysctl -n vm.loadavg
  section network && within netstat -ibn
  section diskio && within ioreg -r -c IOBlockStorageDriver -d 1 -w 0 | grep -e '^+-o' -e '"Statistics"' -e '^@@ late'
}

darwin_slow() {
  section volumes && within df -Pkl
  # It reads what the system has at hand and asks no disk.
  section mounts && within mount
  [ "${processes:-}" = yes ] || return
  section processes && within ps -Aceo pid=,user=,pcpu=,rss=,comm=
}

darwin() {
  section cpu && within top -l 2 -n 0 -s 1 | grep '^CPU usage' | tail -n 1
  darwin_quick
  darwin_slow
}

all() {
  case "$system" in
  Linux) linux_quick && linux_slow ;;
  Darwin) darwin ;;
  esac
  gpu
}

quick() {
  case "$system" in
  Darwin) darwin_quick ;;
  *) linux_quick ;;
  esac
}

# The CPU time of a process means nothing without that of the host at the same moment.
slow() {
  if [ "$system" = Darwin ]; then
    section memory && within sysctl hw.ncpu
    darwin_slow
    return
  fi
  section uptime && cat /proc/uptime
  section stat && grep '^cpu ' /proc/stat
  linux_slow
}

gpu() { section gpu && gpus; }

# Marks each line of its input as text of the reading that the first argument names. A write of up to 512 bytes, or 4096
# on Linux, stays in one piece between the writes of others. So it sends as many whole lines at once as fit, and cuts a
# line that is longer: the next piece starts with a "+". It sends all it holds once its input ends, so an answer waits for
# no other. mawk reads little before that, but its "-W interactive" is no way out: version 1.3.4-20240123, the one of
# Ubuntu 24.04, then loses what follows the first 4096 characters of a line.
if command -v awk >/dev/null 2>&1; then
  label() {
    # shellcheck disable=SC2016
    awk -v "word=$1" -v "limit=$limit" '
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
  if [ "${reader:+yes} $1" = 'yes quick' ]; then
    printf 'quick\n' >&4
  else
    printf '%s >\n' "$1"
  fi
}

# The only reader of the input, which it never leaves to a command. It reads nothing of the host itself. The shell has
# to know all of it before it says that it is ready: some read ahead, and would take a request for a part of the script.
requests() {
  printf '@@ ready %s\n' "$1"
  while read -r word rest; do
    case "$word $rest" in
    "ping "*) printf '@@ pong %s\n' "$rest" ;;
    # A shell can print a word about a program that was ended. It must not pass for the reason of a lost connection.
    "read all" | "read quick" | "read slow" | "read gpu") answer "$rest" </dev/null 2>/dev/null & ;;
    esac
  done
}
# Start one counter reader on the first fast request. A whole reading still uses top.
serve() {
  reader=
  if [ "$system" != Darwin ] || ! command -v osascript >/dev/null || ! perl -MIPC::Open2 -MMIME::Base64 -e 1 2>/dev/null; then
    requests "$system"
    return
  fi
  # shellcheck disable=SC2016
  reader='
    ObjC.import("Foundation");
    ObjC.bindFunction("mach_host_self", ["unsigned int", []]);
    ObjC.bindFunction("host_statistics", ["int", ["unsigned int", "int", "void *", "unsigned int *"]]);
    var host = $.mach_host_self(), data = $.NSMutableData.dataWithLength(16), count = Ref("unsigned int");
    var input = $.NSFileHandle.fileHandleWithStandardInput, output = $.NSFileHandle.fileHandleWithStandardOutput;
    while (input.availableData.length) {
      count[0] = 4;
      if ($.host_statistics(host, 3, data.mutableBytes, count) || count[0] !== 4) break;
      var line = Date.now() / 1000 + " " + ObjC.unwrap(data.base64EncodedStringWithOptions(0)) + "\n";
      output.writeData($(line).dataUsingEncoding($.NSUTF8StringEncoding));
    }'
  # Only the word quick goes down the pipe. All other output goes straight to Mako.
  {
    # shellcheck disable=SC2016
    requests Darwin-fast 4>&1 >&3 | perl -MIPC::Open2 -MMIME::Base64 -e '
      $| = 1;
      $SIG{PIPE} = "IGNORE";
      $SIG{ALRM} = sub { die };
      while (<STDIN>) {
        if ($failed) {
          print "quick |@@ fallback\nquick >\n";
          next;
        }
        eval {
          alarm 30;
          $pid ||= open2($out, $in, "osascript", "-l", "JavaScript", "-e", $ARGV[0]);
          print $in "quick\n" or die;
          my $line = <$out>;
          $line =~ /^(\d+(?:\.\d+)?) (\S+)$/ or die;
          my ($at, $bytes) = ($1, decode_base64($2));
          length($bytes) == 16 or die;
          print "quick |@@ ticks\nquick |$at ", join(" ", unpack("V4", $bytes)), "\nquick >\n";
        };
        alarm 0;
        if ($@) {
          $failed = 1;
          kill 9, $pid if $pid;
          print "quick |@@ fallback\nquick >\n";
        }
      }
      kill 9, $pid if $pid;
      waitpid $pid, 0 if $pid;
    ' "$reader" 2>/dev/null
  } 3>&1
}
serve
