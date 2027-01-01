# What runs this says with `within` how long a program may take.
if command -v nvidia-smi >/dev/null 2>&1; then
  { within nvidia-smi --query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,fan.speed,power.draw,power.limit \
    --format=csv,noheader,nounits 2>/dev/null || echo '@@ failed'; } | sed 's/^/nvidia /'
fi
if [ "$(uname -s)" = Darwin ]; then
  within ioreg -r -c IOAccelerator -d 1 -w 0 | grep -e '"PerformanceStatistics"' -e '^@@ late' | sed 's/^ */apple /'
else
  for device in /sys/class/drm/card[0-9] /sys/class/drm/card[0-9][0-9]; do
    device="$device/device"
    [ -r "$device/gpu_busy_percent" ] || continue
    for sensor in "$device"/hwmon/hwmon*; do break; done
    printf 'amd %s|%s|%s|%s|%s|%s|%s|%s\n' \
      "$(cat "$device/gpu_busy_percent" 2>/dev/null)" \
      "$(cat "$device/mem_info_vram_used" 2>/dev/null)" \
      "$(cat "$device/mem_info_vram_total" 2>/dev/null)" \
      "$(cat "$sensor/temp1_input" 2>/dev/null)" \
      "$(cat "$sensor/power1_average" 2>/dev/null || cat "$sensor/power1_input" 2>/dev/null)" \
      "$(cat "$sensor/power1_cap" 2>/dev/null)" \
      "$(cat "$sensor/pwm1" 2>/dev/null)" \
      "$(cat "$sensor/pwm1_max" 2>/dev/null)"
  done
fi
