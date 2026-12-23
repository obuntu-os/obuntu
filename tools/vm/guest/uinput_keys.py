#!/usr/bin/env python3
"""A virtual keyboard for the VM tests (root, guest only). Unlike wtype it sends real key codes, so Hyprland's shortcuts
see the same keys a person presses.

    sudo python3 uinput_keys.py super+v enter      each argument is one press; "wait" pauses half a second
    sudo python3 uinput_keys.py --stdin            stays plugged in like a real keyboard: one line of presses at a time,
                                                   answers "ok" after each
"""
import fcntl
import os
import struct
import sys
import time

UI_SET_EVBIT, UI_SET_KEYBIT = 0x40045564, 0x40045565
UI_DEV_CREATE, UI_DEV_DESTROY = 0x5501, 0x5502
EV_SYN, EV_KEY = 0, 1
KEYS = {"super": 125, "shift": 42, "ctrl": 29, "alt": 56, "enter": 28, "esc": 1, "down": 108, "up": 103, "v": 47, "l": 38, "k": 37}


def emit(fd, code, value):
    os.write(fd, struct.pack("llHHi", 0, 0, EV_KEY, code, value))
    os.write(fd, struct.pack("llHHi", 0, 0, EV_SYN, 0, 0))
    time.sleep(0.03)


def main() -> int:
    fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
    fcntl.ioctl(fd, UI_SET_EVBIT, EV_KEY)
    for c in range(1, 128):
        fcntl.ioctl(fd, UI_SET_KEYBIT, c)
    os.write(fd, struct.pack("80sHHHHi64i64i64i64i", b"obuntu-test-keyboard", 3, 1, 2, 1, 0, *([0] * 256)))
    fcntl.ioctl(fd, UI_DEV_CREATE)
    time.sleep(1.2)                      # let the compositor pick the device up
    if sys.argv[1:] == ["--stdin"]:
        for line in sys.stdin:
            press(fd, line.split())
            print("ok", flush=True)
    else:
        press(fd, sys.argv[1:])
    fcntl.ioctl(fd, UI_DEV_DESTROY)
    os.close(fd)
    return 0


def press(fd, combos) -> None:
    for combo in combos:
        if combo == "wait":
            time.sleep(0.5)
            continue
        codes = [KEYS[k] for k in combo.split("+")]
        for c in codes:
            emit(fd, c, 1)
        for c in reversed(codes):
            emit(fd, c, 0)
        time.sleep(0.7)


if __name__ == "__main__":
    sys.exit(main())
