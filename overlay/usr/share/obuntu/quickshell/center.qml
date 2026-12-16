//@ pragma AppId dev.obuntu.enterprise
import Quickshell
import qs.overlays

// Enterprise Center as its own app: `qs -p /usr/share/obuntu/quickshell/center.qml` (started by
// `obuntu-enterprise center`). Its own process and window class (dev.obuntu.enterprise), so the dock shows it with its own
// icon, apart from the main shell. The launcher sets OBUNTU_CENTER_SECTION and OBUNTU_CENTER_QUIT_ON_CLOSE=1.
ShellRoot {
    EnterpriseCenter { id: center }
    UiDescribe { roots: [center] }
}
