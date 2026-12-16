#!/usr/bin/env python3
"""A virtual mouse for the VM test (root, guest only): holds the left button, moves by DX DY in small
steps, releases. Hyprland sees a real pointer device, so the picker gets real press / move / release.

    sudo python3 uinput_drag.py DX DY
"""
import fcntl
import os
import struct
import sys
import time

UI_SET_EVBIT, UI_SET_KEYBIT, UI_SET_RELBIT = 0x40045564, 0x40045565, 0x40045566
UI_DEV_CREATE, UI_DEV_DESTROY = 0x5501, 0x5502
EV_SYN, EV_KEY, EV_REL = 0, 1, 2
BTN_LEFT, REL_X, REL_Y = 0x110, 0, 1


def emit(fd, t, c, v):
    os.write(fd, struct.pack("llHHi", 0, 0, t, c, v))
    os.write(fd, struct.pack("llHHi", 0, 0, EV_SYN, 0, 0))


def main() -> int:
    dx, dy = int(sys.argv[1]), int(sys.argv[2])
    fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
    for ev in (EV_KEY, EV_REL):
        fcntl.ioctl(fd, UI_SET_EVBIT, ev)
    fcntl.ioctl(fd, UI_SET_KEYBIT, BTN_LEFT)
    fcntl.ioctl(fd, UI_SET_RELBIT, REL_X)
    fcntl.ioctl(fd, UI_SET_RELBIT, REL_Y)
    os.write(fd, struct.pack("80sHHHHi64i64i64i64i", b"obuntu-test-mouse", 3, 1, 1, 1, 0, *([0] * 256)))
    fcntl.ioctl(fd, UI_DEV_CREATE)
    time.sleep(1.5)                      # let the compositor pick the device up
    emit(fd, EV_KEY, BTN_LEFT, 1)
    time.sleep(0.2)
    steps = 40
    for i in range(steps):
        emit(fd, EV_REL, REL_X, round(dx * (i + 1) / steps) - round(dx * i / steps))
        emit(fd, EV_REL, REL_Y, round(dy * (i + 1) / steps) - round(dy * i / steps))
        time.sleep(0.03)
    time.sleep(0.2)
    emit(fd, EV_KEY, BTN_LEFT, 0)
    time.sleep(0.3)
    fcntl.ioctl(fd, UI_DEV_DESTROY)
    os.close(fd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
