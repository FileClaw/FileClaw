import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

DialogGroup {
    id: proxy
    required property string errorText
    property alias host: proxyHost.text
    property alias port: proxyPort.value
    property alias user: proxyUser.text
    property alias password: proxyPasswordField.text
    readonly property int typeIndex: proxyHttp.checked ? 1 : proxySocks4.checked ? 2 : proxySocks5.checked ? 3 : proxySsh.checked ? 4 : 0
    function selectType(index) {
        const choices = [proxyNone, proxyHttp, proxySocks4, proxySocks5, proxySsh];
        (choices[index] || proxyNone).checked = true;
    }
    component Hint: Controls.Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        color: Qt.alpha(palette.windowText, 0.76)
    }
    page: "proxy"
    title: qsTr("Generic proxy")
    ColumnLayout {
        width: parent.width
        Controls.Label { text: qsTr("Type of generic proxy:") }
        Controls.ButtonGroup { id: proxyTypes }
        Controls.RadioButton { id: proxyNone; text: qsTr("None"); Controls.ButtonGroup.group: proxyTypes }
        Controls.RadioButton { id: proxyHttp; text: qsTr("HTTP/1.1 using CONNECT method"); Controls.ButtonGroup.group: proxyTypes }
        Controls.RadioButton { id: proxySocks4; text: qsTr("SOCKS 4"); Controls.ButtonGroup.group: proxyTypes }
        Controls.RadioButton { id: proxySocks5; text: qsTr("SOCKS 5"); Controls.ButtonGroup.group: proxyTypes }
        Controls.RadioButton { id: proxySsh; text: qsTr("SSH"); Controls.ButtonGroup.group: proxyTypes }
        GridLayout {
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.smallSpacing
            columns: 2
            columnSpacing: 14
            enabled: proxy.typeIndex !== 0
            Controls.Label { text: qsTr("Proxy host:") }
            Controls.TextField {
                id: proxyHost
                Layout.fillWidth: true
                Accessible.name: qsTr("Proxy host")
                inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhUrlCharactersOnly
            }
            Controls.Label { text: qsTr("Proxy port:") }
            Controls.SpinBox {
                id: proxyPort
                from: 1
                to: 65535
                editable: true
                Accessible.name: qsTr("Proxy port")
                textFromValue: value => String(value)
                valueFromText: text => Number(text)
            }
            Controls.Label { text: proxy.typeIndex === 2 ? qsTr("User ID:") : qsTr("Proxy user:") }
            Controls.TextField {
                id: proxyUser
                Layout.fillWidth: true
                Accessible.name: qsTr("Proxy user")
                placeholderText: proxy.typeIndex === 4 ? qsTr("Required") : qsTr("Optional")
            }
            Controls.Label { text: qsTr("Proxy password:") }
            Controls.TextField {
                id: proxyPasswordField
                Layout.fillWidth: true
                enabled: proxy.typeIndex !== 2
                echoMode: TextInput.Password
                Accessible.name: qsTr("Proxy password")
                placeholderText: proxy.typeIndex === 2 ? qsTr("SOCKS 4 has no password")
                               : proxy.typeIndex === 4 ? qsTr("Optional · empty uses the SSH agent and key files")
                               : qsTr("Optional")
            }
        }
        Hint {
            visible: text.length > 0
            text: proxy.errorText
            color: Kirigami.Theme.negativeTextColor
        }
        Hint {
            visible: proxy.typeIndex === 1 || proxy.typeIndex === 3
            text: qsTr("With a user name, the proxy must support TLS with a trusted certificate. Numeric loopback addresses use local, unencrypted proxy authentication. For other proxies, use an SSH jump host.")
        }
        Hint {
            text: qsTr("The proxy looks up the server name. FileClaw still verifies the SFTP server’s host key.")
        }
        Hint {
            visible: proxy.typeIndex === 4
            text: qsTr("An SSH proxy is a jump host, as with ssh -J. You verify its own host key first, then the server’s. Without a proxy password it logs in with the SSH agent and key files from the SFTP page.")
        }
    }
}
