import QtQuick

// The weight that stands for bold in `font.family`. When a variable font
// serves bold text, Qt takes the font's own bold and then thickens it once
// more, so names and titles come out smeared. Semibold is never thickened:
// use it where the face has one, and plain bold everywhere else.
Text {
  readonly property int weight: /semi|demi/i.test(fontInfo.styleName) ? Font.DemiBold : Font.Bold

  visible: false
  // fontInfo describes the face only once there is text to lay out.
  text: "a"
  textFormat: Text.PlainText
  font.weight: Font.DemiBold
}
