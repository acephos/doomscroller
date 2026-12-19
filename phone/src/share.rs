//! "Send to T3": the sheet where the owner may say what to look into, before a post goes to the
//! Social Finds threads in T3 Code.

use super::ui::*;
use rune::{icon, text_input};
use super::*;

/// The post to send. It stays the same one if the monitor moves on meanwhile.
pub struct Draft {
    pub post: Post,
    pub prompt: TextEdit,
}

impl Remote {
    pub(super) fn draft(&mut self) {
        if let Some(post) = &self.status.post {
            self.draft = Some(Draft { post: post.clone(), prompt: TextEdit::new("") });
        }
    }

    fn send_draft(&mut self, tx: &mut Tx) {
        let Some(draft) = self.draft.take() else { return };
        let prompt: String = draft.prompt.text.trim().chars().take(4000).collect();
        self.send(format!("share {}", serde_json::json!({"id": draft.post.id, "prompt": prompt})));
        if let Some(post) = self.status.post.as_mut().filter(|p| p.id == draft.post.id) {
            post.shared = true;
        }
        self.show_off("share", tx);
        self.say("Sent. T3 tells you when it's ready");
    }
}

pub fn sheet(s: &Remote, draft: &Draft, w: f32, h: f32, keyboard: f32) -> El {
    let post = &draft.post;
    let inner = w - 44.0;
    let top = row()
        .w(w)
        .h(52.0)
        .items_center()
        .justify_between()
        .child(title("Send to T3"))
        .child(glyph(s, "cancel", "Cancel", &icons::CLOSE, (52.0, 52.0), |s, _| s.draft = None));
    let find = col()
        .w(w)
        .padding(22.0)
        .gap(8.0)
        .radius(28.0)
        .continuous_corners()
        .fill(card())
        .radial_gradient([0.5, -0.1], [w * 1.1, 200.0], [(0.0, card().mix(teal(), 0.3)), (1.0, card())])
        .child(heading(post.author.clone()).w(inner).truncate())
        .child(small(format!("@{}", post.handle), dim()).w(inner).truncate())
        .children((!post.text.is_empty()).then(|| body(post.text.clone(), ink().alpha(0.88)).w(inner).wrap().max_lines(3)));
    let style = TextStyle::new(17.0, 500.0).lh(24.0);
    let input = text_input(&draft.prompt, style)
        .on_edit(|s: &mut Remote| s.draft.as_mut().map_or(&mut s.typed, |d| &mut d.prompt))
        .key("prompt")
        .label("What should it look into?")
        .placeholder("What should it look into? (optional)", dim())
        .color(ink())
        .w(w)
        .h(128.0)
        .px(18.0)
        .py(16.0)
        .radius(24.0)
        .fill(raised());
    let hint = "Leave it empty and it checks the claims, looks up everything mentioned, GitHub included, \
                and tells you if it's useful.";
    // Above the keyboard, the sheet gives up its picture of the post first.
    let room = h - keyboard;
    let go = press("send", "Send", |s, tx| s.send_draft(tx))
        .size(w, 60.0)
        .radius(22.0)
        .fill(teal())
        .press_fill(teal().mix(black(), 0.25))
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(icon(&icons::SEND_ON, 20.0).color(black()))
                .child(label("Send to Social Finds", black())),
        );
    col()
        .w(w)
        .h(room)
        .gap(14.0)
        .child(top)
        .children((room > 520.0).then_some(find))
        .child(input)
        .child(body(hint, dim()).font(TextStyle::new(14.0, 500.0).lh(20.0)).w(w - 12.0).wrap())
        .child(go)
}
