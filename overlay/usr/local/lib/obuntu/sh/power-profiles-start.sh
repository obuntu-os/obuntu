#!/bin/sh
# Start power-profiles-daemon without its fan half when it has a CPU driver of its own to work with and obuntu-cooling
# looks after the fans. Otherwise exactly as Ubuntu starts it.
ppd=/usr/libexec/power-profiles-daemon
R="${OBUNTU_SYSROOT:-}"
case "$(cat "$R/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver" 2>/dev/null)" in
  intel_pstate|amd-pstate-epp)
    if [ -e "$R/sys/firmware/acpi/platform_profile" ] && [ -e "$R/etc/systemd/system/graphical.target.wants/obuntu-cooling.service" ]; then
      exec ${OBUNTU_SYSROOT:+echo} "$ppd" --block-driver=platform_profile
    fi ;;
esac
exec ${OBUNTU_SYSROOT:+echo} "$ppd"
