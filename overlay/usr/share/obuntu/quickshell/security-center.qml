//@ pragma AppId dev.obuntu.security
import Quickshell
import qs.overlays

// Security Center as its own app: `qs -p /usr/share/obuntu/quickshell/security-center.qml` (started by
// `obuntu-security center open [AREA]`). Its own process and window class (dev.obuntu.security): the dock shows it with
// its own icon, and closing it ends the process (no memory while closed). The launcher sets OBUNTU_SECURITY_AREA and
// OBUNTU_SECURITY_QUIT_ON_CLOSE=1.
ShellRoot {
    SecurityCenter { id: center }
    UiDescribe { roots: [center] }
}
