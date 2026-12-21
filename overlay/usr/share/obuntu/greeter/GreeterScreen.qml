// One monitor of the Obuntu login screen. Pure QtQuick: all state lives on `g` (greeter.qml root).
import QtQuick

Item {
    id: screenRoot
    required property var g
    property bool showLogin: true

    function initials(n) {
        const parts = (n || "?").trim().split(/\s+/)
        return ((parts[0] || "?")[0] + (parts.length > 1 ? parts[parts.length - 1][0] : "")).toUpperCase()
    }
    function alpha(c, a) { return Qt.rgba(c.r, c.g, c.b, a) }

    // Wallpaper (theme artwork) under a soft theme-tinted scrim
    Image {
        id: wall
        anchors.fill: parent
        source: g.wallpaper ? "file://" + g.wallpaper : ""
        fillMode: Image.PreserveAspectCrop
        asynchronous: true
        cache: false
        sourceSize.width: 1920
        opacity: status === Image.Ready ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: 400 } }
    }
    Rectangle {
        anchors.fill: parent
        gradient: Gradient {
            GradientStop { position: 0.0; color: alpha(g.bg, wall.status === Image.Ready ? 0.35 : 1) }
            GradientStop { position: 0.55; color: alpha(g.bg, wall.status === Image.Ready ? 0.55 : 1) }
            GradientStop { position: 1.0; color: alpha(g.bg, wall.status === Image.Ready ? 0.85 : 1) }
        }
    }

    // Clock
    Column {
        id: clock
        anchors.horizontalCenter: parent.horizontalCenter
        y: showLogin ? parent.height * 0.14 : (parent.height - height) / 2
        spacing: 4
        Text {
            anchors.horizontalCenter: parent.horizontalCenter
            text: Qt.formatTime(g.now, "HH:mm")
            color: g.fg
            font.family: "Inter"
            font.weight: Font.Bold
            font.pixelSize: Math.max(64, Math.min(screenRoot.height * 0.11, 120))
        }
        Text {
            anchors.horizontalCenter: parent.horizontalCenter
            text: Qt.formatDate(g.now, "dddd, d MMMM")
            color: g.fg
            opacity: 0.8
            font.family: "Inter"
            font.pixelSize: 20
        }
    }

    // Login card
    Item {
        id: card
        visible: showLogin
        width: 380
        height: col.implicitHeight
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.horizontalCenterOffset: shakeX
        y: Math.max(clock.y + clock.height + 48, parent.height * 0.42)
        property real shakeX: 0

        SequentialAnimation {
            id: shake
            loops: 1
            NumberAnimation { target: card; property: "shakeX"; to: -14; duration: 45 }
            NumberAnimation { target: card; property: "shakeX"; to: 12; duration: 70 }
            NumberAnimation { target: card; property: "shakeX"; to: -8; duration: 60 }
            NumberAnimation { target: card; property: "shakeX"; to: 4; duration: 50 }
            NumberAnimation { target: card; property: "shakeX"; to: 0; duration: 40 }
        }
        Connections {
            target: g
            function onFailed() { shake.restart() }
            function onClearInput() { pw.text = ""; pw.forceActiveFocus() }
        }

        Column {
            id: col
            width: parent.width
            spacing: 14

            // Avatar with user switcher chevrons
            Item {
                width: parent.width
                height: 112
                Rectangle {
                    id: avatar
                    anchors.centerIn: parent
                    width: 104; height: 104; radius: 52
                    color: g.surface
                    border.color: g.accent
                    border.width: 3
                    clip: true
                    Text {
                        anchors.centerIn: parent
                        visible: face.status !== Image.Ready
                        text: g.otherUser ? "?" : initials(g.currentUser.realName)
                        color: g.accent
                        font.family: "Inter"
                        font.weight: Font.DemiBold
                        font.pixelSize: 38
                    }
                    Image {
                        id: face
                        anchors.fill: parent
                        anchors.margins: 3
                        source: !g.otherUser && g.currentUser.avatar ? "file://" + g.currentUser.avatar : ""
                        fillMode: Image.PreserveAspectCrop
                        sourceSize.width: 208
                        visible: status === Image.Ready
                    }
                }
                Repeater {
                    model: g.users.length > 0 ? [-1, 1] : []
                    Rectangle {
                        required property int modelData
                        width: 36; height: 36; radius: 18
                        anchors.verticalCenter: parent.verticalCenter
                        x: modelData < 0 ? avatar.x - 64 : avatar.x + avatar.width + 28
                        color: chevHover.hovered ? alpha(g.surface, 0.9) : "transparent"
                        Text {
                            anchors.centerIn: parent
                            text: modelData < 0 ? "‹" : "›"
                            color: g.fg
                            opacity: 0.85
                            font.pixelSize: 28
                        }
                        HoverHandler { id: chevHover; cursorShape: Qt.PointingHandCursor }
                        TapHandler { onTapped: g.selectUser(parent.modelData) }
                    }
                }
            }

            Text {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                text: g.otherUser ? "Other user" : g.currentUser.realName
                color: g.fg
                font.family: "Inter"
                font.weight: Font.DemiBold
                font.pixelSize: 22
                elide: Text.ElideRight
            }

            // Username (only for "Other user")
            Field {
                id: userField
                visible: g.otherUser
                width: parent.width
                placeholder: "Username"
                g: screenRoot.g
                onTextChanged: g.typedUser = text
                onAccepted: pw.forceActiveFocus()
            }

            Field {
                id: pw
                width: parent.width
                g: screenRoot.g
                secret: !(g.awaitingResponse && g.promptEcho)
                placeholder: g.promptText ? g.promptText : (g.busy ? "Signing in…" : "Password")
                enabled: !g.busy
                onAccepted: g.submit(text)
                Component.onCompleted: if (screenRoot.showLogin) forceActiveFocus()
                Keys.onUpPressed: g.selectUser(-1)
                Keys.onDownPressed: g.selectUser(1)
                Keys.onEscapePressed: { text = ""; g.resetAuth(); g.errorText = "" }
            }

            Rectangle {
                visible: g.capsOn
                anchors.horizontalCenter: parent.horizontalCenter
                width: capsText.implicitWidth + 32
                height: 34
                radius: 17
                color: alpha(g.bg, 0.8)
                border.width: 1
                border.color: g.yellow
                Text {
                    id: capsText
                    anchors.centerIn: parent
                    text: "⇪  Caps Lock is on"
                    color: g.yellow
                    font.family: "Inter"
                    font.weight: Font.DemiBold
                    font.pixelSize: 14
                    Accessible.role: Accessible.AlertMessage
                    Accessible.name: "Caps Lock is on"
                }
            }

            Text {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                text: g.errorText || g.infoText
                visible: text.length > 0
                color: g.errorText ? g.red : g.muted
                font.family: "Inter"
                font.pixelSize: 14
            }
        }
    }

    // Bottom bar: host on the left, session + power on the right
    Item {
        visible: showLogin
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; margins: 28 }
        height: 40

        Row {
            anchors.verticalCenter: parent.verticalCenter
            spacing: 10
            Image {
                source: "file:///usr/share/obuntu/branding/obuntu-mark-white-160.png"
                width: 22; height: 22
                sourceSize.width: 44
                anchors.verticalCenter: parent.verticalCenter
                opacity: 0.9
            }
            Text {
                anchors.verticalCenter: parent.verticalCenter
                text: (g.cfg.hostname || "obuntu") + "  ·  " + (g.cfg.greeting || "Obuntu")
                color: g.fg
                opacity: 0.75
                font.family: "Inter"
                font.pixelSize: 14
            }
        }

        Row {
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            spacing: 8
            Pill {
                g: screenRoot.g
                label: g.currentSession ? g.currentSession.name : "Obuntu"
                icon: "▣"
                visible: (g.cfg.sessions || []).length > 1
                onClicked: g.cycleSession()
            }
            Pill { g: screenRoot.g; icon: "↻"; label: "Restart"; onClicked: g.power("reboot") }
            Pill { g: screenRoot.g; icon: "⏻"; label: "Shut down"; onClicked: g.power("poweroff") }
        }
    }

    component Pill: Rectangle {
        id: pill
        required property var g
        property string label
        property string icon
        signal clicked()
        height: 36
        width: pillRow.implicitWidth + 28
        radius: 18
        color: hov.hovered ? alpha(g.surface, 0.95) : alpha(g.surface, 0.6)
        border.color: hov.hovered ? g.accent : alpha(g.border, 0.8)
        border.width: 1
        Row {
            id: pillRow
            anchors.centerIn: parent
            spacing: 8
            Text { text: pill.icon; color: g.accent; font.pixelSize: 15; anchors.verticalCenter: parent.verticalCenter }
            Text { text: pill.label; color: g.fg; font.family: "Inter"; font.pixelSize: 13; anchors.verticalCenter: parent.verticalCenter }
        }
        HoverHandler { id: hov; cursorShape: Qt.PointingHandCursor }
        TapHandler { onTapped: pill.clicked() }
    }

    component Field: Rectangle {
        id: field
        required property var g
        property alias text: input.text
        property string placeholder
        property bool secret: false
        signal accepted()
        function forceActiveFocus() { input.forceActiveFocus() }
        height: 50
        radius: 14
        color: alpha(g.surface, 0.85)
        border.width: 2
        border.color: input.activeFocus ? (g.errorText ? g.red : g.accent) : alpha(g.border, 0.9)
        Behavior on border.color { ColorAnimation { duration: 150 } }
        opacity: enabled ? 1 : 0.7

        TextInput {
            id: input
            anchors.fill: parent
            anchors.leftMargin: 18
            anchors.rightMargin: 18
            verticalAlignment: TextInput.AlignVCenter
            horizontalAlignment: field.secret ? TextInput.AlignHCenter : TextInput.AlignLeft
            color: g.fg
            selectionColor: g.accent
            font.family: "Inter"
            font.pixelSize: field.secret ? 20 : 16
            font.letterSpacing: field.secret ? 4 : 0
            echoMode: field.secret ? TextInput.Password : TextInput.Normal
            passwordCharacter: "●"
            enabled: field.enabled
            clip: true
            onAccepted: field.accepted()
            Keys.forwardTo: [field]
        }
        Text {
            anchors.centerIn: parent
            visible: input.text.length === 0
            text: field.placeholder
            color: g.muted
            font.family: "Inter"
            font.pixelSize: 15
            font.italic: true
            elide: Text.ElideRight
            width: Math.min(implicitWidth, parent.width - 36)
        }
    }
}
