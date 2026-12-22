// Obuntu graphical login — Quickshell greetd greeter.
// Started by /usr/local/bin/obuntu-greeter inside a locked-down Hyprland.
// Data (users, sessions, per-user theme + wallpaper) comes from $OBUNTU_GREETER_DATA.
import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import Quickshell.Services.Greetd

ShellRoot {
    id: root

    property var cfg: ({ users: [], sessions: [], defaultTheme: { colors: {} } })

    // Index into cfg.users; == users.length means "Other user" (typed username)
    property int userIndex: 0
    property int sessionIndex: 0
    readonly property var users: cfg.users || []
    readonly property bool otherUser: userIndex >= users.length
    readonly property var currentUser: otherUser ? null : users[userIndex]
    readonly property var currentSession: (cfg.sessions || [])[sessionIndex] || null

    readonly property var activeTheme: currentUser && currentUser.theme ? currentUser.theme : (cfg.defaultTheme || {})
    readonly property var c: activeTheme.colors || ({})
    function col(key, fallback) { return c[key] ? c[key] : fallback }
    readonly property color bg: col("bg", "#0b0f17")
    readonly property color surface: col("surface", "#161d2b")
    readonly property color fg: col("fg", "#e6edf3")
    readonly property color muted: col("muted", "#7d8590")
    readonly property color accent: col("accent", "#38bdf8")
    readonly property color accent2: col("accent2", "#22c55e")
    readonly property color border: col("border", "#263042")
    readonly property color red: col("red", "#f43f5e")
    readonly property color yellow: col("yellow", "#f59e0b")
    readonly property string wallpaper: activeTheme.wallpaper || ""

    // Auth state
    property bool sessionOpen: false
    property bool busy: false
    property var pendingResponse: null
    property bool awaitingResponse: false
    property string promptText: ""
    property bool promptEcho: false
    property string errorText: ""
    property string infoText: ""
    property string typedUser: ""
    property int failures: 0
    signal failed()
    signal clearInput()

    property date now: new Date()
    Timer { interval: 1000; running: true; repeat: true; onTriggered: root.now = new Date() }

    FileView {
        id: dataFile
        path: Quickshell.env("OBUNTU_GREETER_DATA") || ""
        blockLoading: true
    }
    FileView { id: stateFile; path: root.cfg.stateFile || ""; blockWrites: true; printErrors: false }
    FileView { id: markerFile; path: Quickshell.env("OBUNTU_GREETER_MARKER") || ""; blockWrites: true }

    Component.onCompleted: {
        try { cfg = JSON.parse(dataFile.text()) } catch (e) { console.warn("greeter data:", e) }
        const u = users.findIndex(x => x.name === cfg.lastUser)
        userIndex = u >= 0 ? u : (users.length ? 0 : users.length)
        const s = (cfg.sessions || []).findIndex(x => x.id === cfg.lastSession)
        sessionIndex = s >= 0 ? s : 0
    }

    function loginName() { return otherUser ? typedUser.trim() : currentUser.name }

    function resetAuth() {
        if (sessionOpen) Greetd.cancelSession()
        sessionOpen = false; busy = false; pendingResponse = null
        awaitingResponse = false; promptText = ""; promptEcho = false; infoText = ""
    }

    function selectUser(delta) {
        if (busy) return
        resetAuth(); errorText = ""
        const n = users.length + 1
        userIndex = ((userIndex + delta) % n + n) % n
        clearInput()
    }

    function cycleSession() {
        const n = (cfg.sessions || []).length
        if (n > 1) sessionIndex = (sessionIndex + 1) % n
    }

    function submit(text) {
        if (busy) return
        errorText = ""
        if (awaitingResponse) {
            // Follow-up PAM prompt (OTP, new password, ...)
            awaitingResponse = false; busy = true; promptText = ""
            Greetd.respond(text)
            return
        }
        const name = loginName()
        if (!name) { errorText = "Enter a username"; return }
        busy = true
        pendingResponse = text
        sessionOpen = true
        Greetd.createSession(name)
    }

    function power(action) {
        powerProc.command = ["systemctl", action]
        powerProc.running = true
    }
    Process { id: powerProc }

    // Caps Lock, from the keyboard's own light: said in words next to the password box
    property bool capsOn: false
    Process {
        running: true
        command: ["/usr/local/bin/obuntu-capslock", "--watch"]
        stdout: SplitParser { onRead: line => root.capsOn = String(line).trim() === "on" }
        onExited: root.capsOn = false
    }

    Connections {
        target: Greetd

        function onAuthMessage(message, error, responseRequired, echoResponse) {
            if (error) { root.errorText = message; return }
            if (!responseRequired) { root.infoText = message; return }
            if (root.pendingResponse !== null && !echoResponse) {
                Greetd.respond(root.pendingResponse)
                root.pendingResponse = null
                return
            }
            if (root.pendingResponse !== null && echoResponse && /login|user/i.test(message)) {
                Greetd.respond(root.loginName())
                return
            }
            root.promptText = message.trim()
            root.promptEcho = echoResponse
            root.awaitingResponse = true
            root.busy = false
            root.clearInput()
        }

        function onReadyToLaunch() {
            const name = root.loginName()
            const sess = root.currentSession
            const cmd = sess && sess.exec && sess.exec.length ? sess.exec : ["/usr/local/bin/obuntu-session"]
            if (root.cfg.stateFile)
                stateFile.setText(JSON.stringify({ user: name, session: sess ? sess.id : "obuntu" }) + "\n")
            if (markerFile.path) markerFile.setText("1\n")
            root.infoText = "Starting " + (sess ? sess.name : "Obuntu") + "…"
            Greetd.launch(cmd, [], true)
        }

        function onAuthFailure(message) {
            root.sessionOpen = false
            root.busy = false
            root.pendingResponse = null
            root.awaitingResponse = false
            root.promptText = ""
            root.infoText = ""
            root.failures += 1
            root.errorText = root.failures > 1 ? "Incorrect password (" + root.failures + " attempts)" : "Incorrect password"
            root.failed()
            root.clearInput()
        }

        function onError(error) {
            root.errorText = error
            root.resetAuth()
            root.clearInput()
        }
    }

    Variants {
        model: Quickshell.screens

        PanelWindow {
            id: win
            required property var modelData
            readonly property bool primary: modelData === Quickshell.screens[0]

            screen: modelData
            anchors { top: true; bottom: true; left: true; right: true }
            exclusionMode: ExclusionMode.Ignore
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.namespace: "obuntu-greeter"
            WlrLayershell.keyboardFocus: primary ? WlrKeyboardFocus.Exclusive : WlrKeyboardFocus.None
            color: root.bg

            GreeterScreen {
                anchors.fill: parent
                g: root
                showLogin: win.primary
            }
        }
    }
}
