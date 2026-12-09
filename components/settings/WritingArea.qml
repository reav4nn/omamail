pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import "../../Format.js" as Fmt

// A plain-text signature for each account. It saves as you type and when
// the field is left; an empty field means no signature.
AreaPage {
  id: root

  Repeater {
    model: root.app.accounts

    FieldRow {
      required property var modelData
      readonly property string email: String(modelData.email || "")
      title: email
      wide: true
      multiLine: true
      idleSave: 600
      maximumLength: 2000
      placeholder: "No signature"
      saved: Fmt.signatureFor(root.app.settings.signatures, email)
      save: function(text, done) { root.app.saveSetting("signature", { email: email, text: text }, done) }
    }
  }
}
