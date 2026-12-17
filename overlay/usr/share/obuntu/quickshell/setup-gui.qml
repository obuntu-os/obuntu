//@ pragma AppId dev.obuntu.setup
import Quickshell
import qs.installer
import qs.overlays

// Obuntu Graphical Installer & Setup Customizer (`obuntu-setup-gui` / `obuntu-setup-gui --install`).
// Own process and app id (dev.obuntu.setup). Supports ISO Install mode (6 steps) and Post-Install
// Customizer mode (5 steps, skipping Disk & Account).
ShellRoot {
    SetupWizard { id: wizard }
    UiDescribe { roots: [wizard] }
}
