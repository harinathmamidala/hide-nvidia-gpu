// Runs inside plasmashell, so the icon needs no process of its own. All logic
// is in the hidedgpu command; this only shows its answer and runs it.
import QtQuick
import QtQuick.Layouts
import Qt.labs.folderlistmodel
import org.kde.kirigami as Kirigami
import org.kde.plasma.components as PlasmaComponents
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.plasma5support as P5Support
import org.kde.plasma.plasmoid

PlasmoidItem {
    id: root

    readonly property string command: "@BINDIR@/hidedgpu"
    property var gpu: ({ "class": "absent", "text": "NVIDIA GPU", "detail": "", "icon": "hidedgpu-hidden-symbolic" })
    property string message: ""
    property bool busy: false
    // The last attempt to hide it failed only because programs use it.
    property bool inUse: false

    function refresh() {
        runner.connectSource(command + " status --json");
    }
    function start(action) {
        if (busy) {
            return;
        }
        busy = true;
        inUse = false;
        message = "";
        runner.connectSource(command + " " + action);
    }

    Plasmoid.icon: gpu.icon
    toolTipMainText: gpu.text
    toolTipSubText: gpu.detail

    Component.onCompleted: refresh()
    onExpandedChanged: {
        if (expanded) {
            refresh();
        } else if (!busy) {
            inUse = false;
            message = "";
        }
    }

    P5Support.DataSource {
        id: runner
        engine: "executable"
        onNewData: (source, data) => {
            disconnectSource(source);
            if (source.endsWith("--json")) {
                try {
                    root.gpu = JSON.parse(data["stdout"]);
                } catch (e) {
                    root.message = i18n("Could not run %1", root.command);
                }
                return;
            }
            root.busy = false;
            root.inUse = data["exit code"] === 6;
            root.message = (data["exit code"] === 0 ? data["stdout"] : data["stderr"]).trim();
            root.refresh();
        }
    }

    // Notices changes made elsewhere, such as from a terminal.
    FolderListModel {
        folder: "file:///run/hidedgpu"
        nameFilters: ["hidden"]
        showDirs: false
        onCountChanged: root.refresh()
    }

    fullRepresentation: Item {
        Layout.minimumWidth: Kirigami.Units.gridUnit * 18
        Layout.minimumHeight: column.implicitHeight + 2 * column.anchors.margins

        ColumnLayout {
            id: column
            anchors.fill: parent
            anchors.margins: Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.largeSpacing

            Kirigami.Heading {
                Layout.fillWidth: true
                level: 3
                text: root.gpu.text
                wrapMode: Text.Wrap
            }
            PlasmaComponents.Label {
                Layout.fillWidth: true
                text: root.gpu.detail
                wrapMode: Text.Wrap
            }
            PlasmaComponents.Label {
                Layout.fillWidth: true
                visible: text.length > 0
                text: root.message
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
            }
            RowLayout {
                PlasmaComponents.Button {
                    enabled: !root.busy
                    text: root.gpu["class"] === "available" ? i18n("Hide GPU") : i18n("Restore GPU")
                    onClicked: root.start(root.gpu["class"] === "available" ? "hide" : "restore")
                }
                PlasmaComponents.Button {
                    visible: root.inUse
                    text: i18n("Hide Anyway")
                    onClicked: root.start("hide --force")
                }
                PlasmaComponents.BusyIndicator {
                    visible: root.busy
                    running: root.busy
                }
            }
            Item {
                Layout.fillHeight: true
            }
        }
    }
}
