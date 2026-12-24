"""Ubuntu's own `gi` (PyGObject) for the voice service, which runs in a private Python environment.

~/.local/share/obuntu/dictate-venv holds the speech engine and sees none of Ubuntu's Python packages. PyGObject comes
only from Ubuntu (python3-gi), so `import gi` failed there, silently, and the service never knew that a text box or a
password box had the keyboard: every spoken sentence looked like a request. Only `gi` is borrowed: no other system
package can take the place of one in the environment.
"""
from __future__ import annotations

import sys

DIST = "/usr/lib/python3/dist-packages"


def ensure(dist: str = DIST) -> bool:
    """Make `import gi` work; False when it cannot (python3-gi missing, or built for another Python)."""
    try:
        import gi  # type: ignore  # noqa: F401
        return True
    except ImportError:
        pass
    if dist in sys.path:
        return False
    sys.path.append(dist)
    try:
        import gi  # type: ignore  # noqa: F401
        return True
    except ImportError:
        sys.modules.pop("gi", None)
        return False
    finally:
        sys.path.remove(dist)
