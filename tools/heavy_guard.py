"""Run a heavy tool (practice VM, model training) inside obuntu-heavy.slice.

    import heavy_guard; heavy_guard.reexec()      # at the top of main, only when run as a program

Re-runs the same command under `systemd-run --user --scope --slice=obuntu-heavy.slice` with a low
CPU/IO weight, the CPU cap of the "Background AI work" setting (Light 25% / Normal 50% / Full: none),
nice 19 and idle I/O; the guard pauses it above 90 °C. A no-op when it already runs there, when
there is no user session (CI, a server), or with OBUNTU_HEAVY=off. Logic: overlay/usr/local/lib/obuntu/power/heavy.py.
"""
import pathlib
import sys

_HERE = pathlib.Path(__file__).resolve().parent


def reexec() -> None:
    for lib in (_HERE.parent / "overlay/usr/local/lib/obuntu", pathlib.Path("/usr/local/lib/obuntu")):
        if (lib / "power/heavy.py").is_file():
            if str(lib) not in sys.path:
                sys.path.append(str(lib))
            try:
                from power import heavy
            except ImportError:
                return
            heavy.reexec([sys.executable, *sys.argv])
            return
