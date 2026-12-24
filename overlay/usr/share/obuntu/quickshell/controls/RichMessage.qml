import Quickshell
import QtQuick
import QtQuick.Layouts
import qs.theme
import "RichTextRender.js" as RT

// Renders Markdown + sanitized HTML in T3 Chat style:
// - Headings, bold/italic/strikethrough, inline code, lists, links (safe schemes only)
// - Blockquotes with accent bar, horizontal rules, styled GFM tables
// - Fenced code cards with language label + one-click Copy button
// - HTML blocks & ```html fences with inline Preview / Code toggle + Open in browser
ColumnLayout {
    id: root
    property string text: ""
    property color textColor: Theme.c.fg
    property int textSize: Theme.text
    property int monoSize: Theme.textMd
    property bool compact: false

    spacing: 0        // each block says how far it stands from the one above (gapAbove)

    // List entries keep together; a heading, code or a table gets air around it
    function gapAbove(i) {
        if (i === 0) return 0;
        const cur = root.blocks[i].type, prev = root.blocks[i - 1].type;
        if (cur === "item" && (prev === "item" || prev === "rich")) return root.compact ? 2 : Theme.space1;
        return root.compact ? Theme.space2 - 2 : Theme.space2 + 2;
    }
    readonly property int indentStep: 22

    readonly property var palette: ({
        fg: String(root.textColor),
        muted: String(Theme.c.muted),
        accent: String(Theme.c.accent),
        bg: String(Theme.c.bg),
        surface: String(Theme.c.surface),
        border: String(Theme.c.border),
        codeBg: String(Theme.dark ? Qt.lighter(Theme.c.surface, 1.15) : Qt.darker(Theme.c.surface, 1.06)),
        linkColor: String(Theme.c.accent),
        font: Theme.font,
        mono: Theme.mono,
        textSize: root.textSize,
        monoSize: root.monoSize
    })

    readonly property var blocks: RT.parseBlocks(root.text, root.palette)

    function openSafeUrl(url) {
        if (RT.isBrowserSafeUrl(url)) {
            Qt.openUrlExternally(url);
        }
    }

    function copyText(str) {
        if (!str) return;
        Quickshell.execDetached(["wl-copy", "--", String(str)]);
    }

    function openHtmlInBrowser(rawHtml) {
        const doc = RT.buildStandaloneHtmlPreview(rawHtml, root.palette);
        Quickshell.execDetached([
            "python3", "-c",
            "import hashlib, os, subprocess, sys; "
            + "s = sys.argv[1]; "
            + "h = hashlib.sha256(s.encode('utf-8')).hexdigest()[:12]; "
            + "p = os.path.join('/tmp', 'obuntu-ai-preview-' + h + '.html'); "
            + "open(p, 'w', encoding='utf-8').write(s); "
            + "subprocess.Popen(['xdg-open', p])",
            doc
        ]);
    }

    component MiniAction: Rectangle {
        id: act
        property string label: ""
        property string icon: ""
        property bool active: false
        signal clicked()
        implicitWidth: actRow.implicitWidth + 14
        implicitHeight: 22
        radius: Theme.radiusXs
        color: act.active ? Theme.alpha(Theme.c.accent, Theme.activeAlpha)
             : (actMa.containsMouse ? Theme.alpha(Theme.c.fg, Theme.hoverAlpha) : "transparent")
        border.width: act.active ? 1 : 0
        border.color: Theme.alpha(Theme.c.accent, 0.45)
        activeFocusOnTab: true
        Keys.onPressed: ev => { if (Theme.isActivate(ev)) { act.clicked(); ev.accepted = true; } }
        Accessible.role: Accessible.Button
        Accessible.name: act.label
        Accessible.focusable: true
        Accessible.onPressAction: act.clicked()
        FocusRing {}
        Row {
            id: actRow
            anchors.centerIn: parent
            spacing: Theme.space1
            Text {
                visible: act.icon !== ""
                text: act.icon
                color: act.active ? Theme.c.fg : Theme.c.muted
                font.family: Theme.mono
                font.pixelSize: Theme.textXs
                anchors.verticalCenter: parent.verticalCenter
            }
            Text {
                text: act.label
                color: act.active ? Theme.c.fg : Theme.c.muted
                font.family: Theme.font
                font.pixelSize: Theme.textXs
                font.weight: act.active ? Font.DemiBold : Font.Medium
                anchors.verticalCenter: parent.verticalCenter
            }
        }
        MouseArea {
            id: actMa
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: act.clicked()
        }
    }

    Repeater {
        model: root.blocks
        delegate: Item {
            id: blk
            required property var modelData
            required property int index
            Layout.fillWidth: true
            Layout.topMargin: root.gapAbove(index)
            Layout.leftMargin: (blk.modelData.depth || 0) * root.indentStep
            implicitHeight: blockLoader.implicitHeight
            implicitWidth: blockLoader.item ? blockLoader.item.naturalWidth || 0 : 0

            Loader {
                id: blockLoader
                width: parent.width
                sourceComponent: {
                    const k = blk.modelData.type;
                    if (k === "code") return codeBlockComp;
                    if (k === "item") return itemBlockComp;
                    if (k === "html") return htmlBlockComp;
                    if (k === "table") return tableBlockComp;
                    if (k === "quote") return quoteBlockComp;
                    if (k === "hr") return hrBlockComp;
                    return richBlockComp;
                }
                property var itemData: blk.modelData
            }
        }
    }

    // Standard Markdown prose / headings / lists
    Component {
        id: richBlockComp
        Text {
            readonly property real naturalWidth: implicitWidth
            width: parent ? parent.width : 0
            text: itemData.html || ""
            Accessible.role: Accessible.StaticText
            Accessible.name: RT.words(itemData.html || "")
            textFormat: Text.RichText
            wrapMode: Text.Wrap
            color: root.textColor
            linkColor: Theme.c.accent
            font.family: Theme.font
            font.pixelSize: root.textSize
            lineHeight: 1.38
            onLinkActivated: link => root.openSafeUrl(link)
            MouseArea {
                anchors.fill: parent
                acceptedButtons: Qt.NoButton
                cursorShape: parent.hoveredLink ? Qt.PointingHandCursor : Qt.ArrowCursor
            }
        }
    }

    // One list entry: its number, dot or tick box, and the words beside it
    Component {
        id: itemBlockComp
        Item {
            readonly property real naturalWidth: root.indentStep + itemTxt.implicitWidth
            width: parent ? parent.width : 0
            implicitHeight: itemTxt.implicitHeight
            Text {
                readonly property string box: itemData.marker === "☑" ? "󰄲" : (itemData.marker === "☐" ? "󰄱" : "")
                width: root.indentStep - 6
                horizontalAlignment: /^\d/.test(itemData.marker || "") ? Text.AlignRight : Text.AlignHCenter
                text: box || itemData.marker || ""
                textFormat: Text.PlainText
                color: itemData.marker === "☑" ? Theme.greenText : Theme.c.muted
                font.family: box ? Theme.mono : Theme.font
                font.pixelSize: root.textSize
                lineHeight: 1.38
            }
            Text {
                id: itemTxt
                x: root.indentStep
                width: parent.width - x
                text: itemData.html || ""
                Accessible.role: Accessible.StaticText
                Accessible.name: RT.words(itemData.html || "")
                textFormat: Text.RichText
                wrapMode: Text.Wrap
                color: root.textColor
                linkColor: Theme.c.accent
                font.family: Theme.font
                font.pixelSize: root.textSize
                lineHeight: 1.38
                onLinkActivated: link => root.openSafeUrl(link)
                MouseArea {
                    anchors.fill: parent
                    acceptedButtons: Qt.NoButton
                    cursorShape: parent.hoveredLink ? Qt.PointingHandCursor : Qt.ArrowCursor
                }
            }
        }
    }

    // Horizontal rule
    Component {
        id: hrBlockComp
        Item {
            width: parent ? parent.width : 0
            implicitHeight: 12
            Rectangle {
                anchors.verticalCenter: parent.verticalCenter
                width: parent.width
                height: 1
                color: Theme.c.border
            }
        }
    }

    // Blockquote
    Component {
        id: quoteBlockComp
        Rectangle {
            width: parent ? parent.width : 0
            readonly property real naturalWidth: qTxt.implicitWidth + Theme.space3 * 2 + 2
            implicitHeight: qTxt.implicitHeight + Theme.space3
            radius: Theme.radiusSm
            color: Theme.alpha(Theme.c.surface, 0.55)
            Rectangle {
                width: 3
                anchors.left: parent.left
                anchors.top: parent.top
                anchors.bottom: parent.bottom
                radius: 2
                color: Theme.alpha(Theme.c.accent, 0.65)
            }
            Text {
                id: qTxt
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.leftMargin: Theme.space3 + 2
                anchors.rightMargin: Theme.space3
                text: itemData.html || ""
                Accessible.role: Accessible.StaticText
                Accessible.name: RT.words(itemData.html || "")
                textFormat: Text.RichText
                wrapMode: Text.Wrap
                color: Theme.c.muted
                linkColor: Theme.c.accent
                font.family: Theme.font
                font.pixelSize: root.textSize
                font.italic: true
                lineHeight: 1.35
                onLinkActivated: link => root.openSafeUrl(link)
            }
        }
    }

    // GFM Table
    Component {
        id: tableBlockComp
        Rectangle {
            id: tblCard
            readonly property real naturalWidth: 480
            width: parent ? parent.width : 0
            implicitHeight: tblCol.implicitHeight + 2
            radius: Theme.radiusMd
            color: Theme.c.bg
            border.width: 1
            border.color: Theme.c.border
            clip: true

            ColumnLayout {
                id: tblCol
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: 1
                spacing: 0

                // Header row
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: hdrRow.implicitHeight + Theme.space2
                    color: Theme.c.surface
                    RowLayout {
                        id: hdrRow
                        anchors.fill: parent
                        anchors.leftMargin: Theme.space2
                        anchors.rightMargin: Theme.space2
                        spacing: Theme.space2
                        Repeater {
                            model: itemData.headers || []
                            delegate: Text {
                                required property string modelData
                                required property int index
                                Layout.fillWidth: true
                                Layout.preferredWidth: 1
                                wrapMode: Text.Wrap
                                textFormat: Text.RichText
                                text: modelData
                                Accessible.role: Accessible.StaticText
                                Accessible.name: RT.words(modelData)
                                color: Theme.c.fg
                                linkColor: Theme.c.accent
                                font.family: Theme.font
                                font.pixelSize: Theme.textMd
                                font.weight: Font.DemiBold
                                horizontalAlignment: {
                                    const al = (itemData.alignments || [])[index] || "left";
                                    return al === "center" ? Text.AlignHCenter : (al === "right" ? Text.AlignRight : Text.AlignLeft);
                                }
                                onLinkActivated: link => root.openSafeUrl(link)
                            }
                        }
                    }
                }

                // Body rows
                Repeater {
                    model: itemData.rows || []
                    delegate: Rectangle {
                        required property var modelData
                        required property int index
                        Layout.fillWidth: true
                        implicitHeight: rowLay.implicitHeight + Theme.space2
                        color: index % 2 === 1 ? Theme.alpha(Theme.c.surface, 0.45) : "transparent"
                        Rectangle {
                            anchors.left: parent.left; anchors.right: parent.right; anchors.top: parent.top
                            height: 1; color: Theme.c.border
                        }
                        RowLayout {
                            id: rowLay
                            anchors.fill: parent
                            anchors.leftMargin: Theme.space2
                            anchors.rightMargin: Theme.space2
                            spacing: Theme.space2
                            Repeater {
                                model: modelData || []
                                delegate: Text {
                                    required property string modelData
                                    required property int index
                                    Layout.fillWidth: true
                                    Layout.preferredWidth: 1
                                    wrapMode: Text.Wrap
                                    textFormat: Text.RichText
                                    text: modelData
                                    Accessible.role: Accessible.StaticText
                                    Accessible.name: RT.words(modelData)
                                    color: root.textColor
                                    linkColor: Theme.c.accent
                                    font.family: Theme.font
                                    font.pixelSize: Theme.textMd
                                    horizontalAlignment: {
                                        const al = (itemData.alignments || [])[index] || "left";
                                        return al === "center" ? Text.AlignHCenter : (al === "right" ? Text.AlignRight : Text.AlignLeft);
                                    }
                                    onLinkActivated: link => root.openSafeUrl(link)
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Fenced Code Card (with Copy, and Preview / Code + Browser for ```html)
    Component {
        id: codeBlockComp
        Rectangle {
            id: codeCard
            readonly property real naturalWidth: Math.min(560, codeTxt.implicitWidth + Theme.space4 * 2)
            property bool previewMode: false
            property bool copied: false
            width: parent ? parent.width : 0
            implicitHeight: codeCol.implicitHeight
            radius: Theme.radiusMd
            color: Theme.c.surface
            border.width: 1
            border.color: Theme.c.border
            clip: true

            Timer { id: copyReset; interval: 1600; onTriggered: codeCard.copied = false }

            ColumnLayout {
                id: codeCol
                width: parent.width
                spacing: 0

                // Header bar
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: 30
                    color: Theme.alpha(Theme.c.bg, 0.45)
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: Theme.space3
                        anchors.rightMargin: Theme.space2
                        spacing: Theme.space1
                        Text {
                            text: (itemData.lang || "code").toUpperCase()
                            color: Theme.c.muted
                            font.family: Theme.mono
                            font.pixelSize: Theme.textXs
                            font.weight: Font.DemiBold
                        }
                        Item { Layout.fillWidth: true }
                        MiniAction {
                            visible: !!itemData.isHtml
                            label: "Code"
                            active: !codeCard.previewMode
                            onClicked: codeCard.previewMode = false
                        }
                        MiniAction {
                            visible: !!itemData.isHtml
                            label: "Preview"
                            active: codeCard.previewMode
                            onClicked: codeCard.previewMode = true
                        }
                        MiniAction {
                            visible: !!itemData.isHtml
                            icon: "󰏌"
                            label: "Browser"
                            onClicked: root.openHtmlInBrowser(itemData.code || "")
                        }
                        MiniAction {
                            icon: codeCard.copied ? "󰄬" : "󰆏"
                            label: codeCard.copied ? "Copied" : "Copy"
                            onClicked: {
                                root.copyText(itemData.code || "");
                                codeCard.copied = true;
                                copyReset.restart();
                            }
                        }
                    }
                    Rectangle {
                        anchors.left: parent.left; anchors.right: parent.right; anchors.bottom: parent.bottom
                        height: 1; color: Theme.c.border
                    }
                }

                // Code source view
                Flickable {
                    visible: !codeCard.previewMode
                    Layout.fillWidth: true
                    implicitHeight: Math.min(360, codeTxt.implicitHeight + Theme.space4)
                    contentWidth: Math.max(width, codeTxt.implicitWidth + Theme.space4)
                    contentHeight: codeTxt.implicitHeight + Theme.space4
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    Text {
                        id: codeTxt
                        x: Theme.space3
                        y: Theme.space2
                        text: itemData.code || ""
                        textFormat: Text.PlainText
                        color: Theme.c.fg
                        font.family: Theme.mono
                        font.pixelSize: root.monoSize
                        lineHeight: 1.35
                    }
                }

                // Inline sanitized HTML preview (for ```html blocks)
                Item {
                    visible: codeCard.previewMode && !!itemData.isHtml
                    Layout.fillWidth: true
                    implicitHeight: htmlPrevTxt.implicitHeight + Theme.space4
                    Text {
                        id: htmlPrevTxt
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.top: parent.top
                        anchors.margins: Theme.space3
                        text: itemData.safePreviewHtml || ""
                        Accessible.role: Accessible.StaticText
                        Accessible.name: RT.words(itemData.safePreviewHtml || "")
                        textFormat: Text.RichText
                        wrapMode: Text.Wrap
                        color: root.textColor
                        linkColor: Theme.c.accent
                        font.family: Theme.font
                        font.pixelSize: root.textSize
                        lineHeight: 1.38
                        onLinkActivated: link => root.openSafeUrl(link)
                    }
                }
            }
        }
    }

    // Standalone sanitized HTML block (renders inline by default, toggleable to Source + Open in browser)
    Component {
        id: htmlBlockComp
        Rectangle {
            id: htmlCard
            property bool showSource: false
            property bool copied: false
            width: parent ? parent.width : 0
            implicitHeight: htmlCol.implicitHeight
            radius: Theme.radiusMd
            color: itemData.isComplex ? Theme.alpha(Theme.c.surface, 0.5) : "transparent"
            border.width: itemData.isComplex ? 1 : 0
            border.color: Theme.c.border
            clip: true

            Timer { id: htmlCopyReset; interval: 1600; onTriggered: htmlCard.copied = false }

            ColumnLayout {
                id: htmlCol
                width: parent.width
                spacing: 0

                Rectangle {
                    visible: !!itemData.isComplex
                    Layout.fillWidth: true
                    implicitHeight: 28
                    color: Theme.alpha(Theme.c.bg, 0.35)
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: Theme.space3
                        anchors.rightMargin: Theme.space2
                        spacing: Theme.space1
                        Text {
                            text: "HTML"
                            color: Theme.c.muted
                            font.family: Theme.mono
                            font.pixelSize: Theme.textXs
                            font.weight: Font.DemiBold
                        }
                        Item { Layout.fillWidth: true }
                        MiniAction {
                            label: "Preview"
                            active: !htmlCard.showSource
                            onClicked: htmlCard.showSource = false
                        }
                        MiniAction {
                            label: "Source"
                            active: htmlCard.showSource
                            onClicked: htmlCard.showSource = true
                        }
                        MiniAction {
                            icon: "󰏌"
                            label: "Browser"
                            onClicked: root.openHtmlInBrowser(itemData.raw || "")
                        }
                        MiniAction {
                            icon: htmlCard.copied ? "󰄬" : "󰆏"
                            label: htmlCard.copied ? "Copied" : "Copy"
                            onClicked: {
                                root.copyText(itemData.raw || "");
                                htmlCard.copied = true;
                                htmlCopyReset.restart();
                            }
                        }
                    }
                    Rectangle {
                        anchors.left: parent.left; anchors.right: parent.right; anchors.bottom: parent.bottom
                        height: 1; color: Theme.c.border
                    }
                }

                Text {
                    visible: !htmlCard.showSource
                    Layout.fillWidth: true
                    Layout.margins: itemData.isComplex ? Theme.space3 : 0
                    text: itemData.safeHtml || ""
                    Accessible.role: Accessible.StaticText
                    Accessible.name: RT.words(itemData.safeHtml || "")
                    textFormat: Text.RichText
                    wrapMode: Text.Wrap
                    color: root.textColor
                    linkColor: Theme.c.accent
                    font.family: Theme.font
                    font.pixelSize: root.textSize
                    lineHeight: 1.38
                    onLinkActivated: link => root.openSafeUrl(link)
                }

                Flickable {
                    visible: htmlCard.showSource
                    Layout.fillWidth: true
                    implicitHeight: Math.min(300, htmlSrcTxt.implicitHeight + Theme.space4)
                    contentWidth: Math.max(width, htmlSrcTxt.implicitWidth + Theme.space4)
                    contentHeight: htmlSrcTxt.implicitHeight + Theme.space4
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    Text {
                        id: htmlSrcTxt
                        x: Theme.space3
                        y: Theme.space2
                        text: itemData.raw || ""
                        textFormat: Text.PlainText
                        color: Theme.c.fg
                        font.family: Theme.mono
                        font.pixelSize: root.monoSize
                    }
                }
            }
        }
    }
}
