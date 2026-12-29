import QtQuick
import QtQuick.Layouts
import qs.controls
import qs.theme

// Network panel header: title, Aeroplane mode switch, and the Wi-Fi | VPN |
// Tailscale | Wired tabs. Shared by the Network section and the Tailscale section
// (Tailscale keeps its own section in QuickPanel; its tab just switches to it).
// Keyboard: Tab lands on the current tab, Left/Right/Home/End switch tabs.
ColumnLayout {
    id: nt
    required property var qp
    property bool airplane: false
    signal airplaneToggled()
    readonly property string current: qp.section === "tailscale" ? "tailscale" : qp.netTab
    readonly property var tabs: [
        { id: "wifi", label: "Wi-Fi" }, { id: "vpn", label: "VPN" },
        { id: "tailscale", label: "Tailscale" }, { id: "wired", label: "Wired" }
    ]
    Layout.fillWidth: true
    spacing: 8

    function pick(id) {
        if (id === "tailscale") { nt.qp.section = "tailscale"; return; }
        nt.qp.netTab = id;
        if (nt.qp.section !== "network") nt.qp.section = "network";
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: 8
        Text {
            Layout.fillWidth: true
            text: "Network"
            color: Theme.c.fg
            font.family: Theme.font; font.pixelSize: Theme.textLg; font.weight: Font.DemiBold
        }
        Text {
            text: "Aeroplane mode"
            color: Theme.c.muted
            font.family: Theme.font; font.pixelSize: Theme.textSm
        }
        ObToggle {
            readonly property bool notFirst: true       // one Enter on a just-opened panel would cut the connection
            label: "Aeroplane mode"
            description: "Turns every radio off: Wi-Fi, Bluetooth, mobile broadband"
            checked: nt.airplane
            onToggled: nt.airplaneToggled()
        }
    }

    Rectangle {
        Layout.fillWidth: true
        implicitHeight: 30
        radius: Theme.radiusMd
        color: Theme.c.surface
        Accessible.role: Accessible.PageTabList
        Accessible.name: "Network"
        RowLayout {
            anchors.fill: parent
            anchors.margins: 3
            spacing: 3
            Repeater {
                id: tabRep
                model: nt.tabs
                delegate: Rectangle {
                    id: tb
                    required property var modelData
                    required property int index
                    readonly property bool on: nt.current === modelData.id
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    radius: Theme.radiusSm
                    color: on ? Theme.c.bg : (tbMa.containsMouse ? Qt.lighter(Theme.c.surface, 1.3) : "transparent")
                    border.width: on ? 1 : 0
                    border.color: Theme.c.border
                    activeFocusOnTab: on
                    Accessible.role: Accessible.PageTab
                    Accessible.name: modelData.label
                    Accessible.selected: on
                    Accessible.focusable: true
                    Accessible.onPressAction: nt.pick(modelData.id)
                    FocusRing {}
                    function go(i) {
                        const n = nt.tabs.length;
                        const j = (i + n) % n;
                        nt.pick(nt.tabs[j].id);
                        Qt.callLater(() => { const it = tabRep.itemAt(j); if (it) it.forceActiveFocus(Qt.TabFocusReason); });
                    }
                    Keys.onPressed: ev => {
                        if (Theme.isActivate(ev)) { nt.pick(modelData.id); ev.accepted = true; }
                        else if (ev.key === Qt.Key_Right) { go(index + 1); ev.accepted = true; }
                        else if (ev.key === Qt.Key_Left) { go(index - 1); ev.accepted = true; }
                        else if (ev.key === Qt.Key_Home) { go(0); ev.accepted = true; }
                        else if (ev.key === Qt.Key_End) { go(nt.tabs.length - 1); ev.accepted = true; }
                    }
                    Text {
                        anchors.centerIn: parent
                        text: tb.modelData.label
                        color: tb.on ? Theme.c.fg : Theme.c.muted
                        font.family: Theme.font; font.pixelSize: Theme.textMd
                        font.weight: tb.on ? Font.DemiBold : Font.Normal
                    }
                    MouseArea {
                        id: tbMa
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: nt.pick(tb.modelData.id)
                    }
                }
            }
        }
    }
}
