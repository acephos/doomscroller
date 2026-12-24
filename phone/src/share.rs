//! "Send to T3" sheet: a post with an optional prompt, the harness and model it goes to, and the chat it became.

use super::ui::*;
use super::*;
use rune::{ScrollSpec, icon, text_input};

#[derive(Clone, Default, PartialEq, Serialize)]
pub struct Pick { pub harness: String, pub model: String, pub effort: String }
pub struct Harness { pub id: String, pub name: String, pub models: Vec<Model> }
pub struct Model { pub id: String, pub name: String, pub usual: String, pub efforts: Vec<(String, String)> }

/// What T3 on the computer offers, and what was picked last.
#[derive(Default)]
pub struct Menu { pub harnesses: Vec<Harness>, pub pick: Pick }

impl Menu {
    fn find(&self, pick: &Pick) -> Option<(&Harness, &Model)> {
        let harness = self.harnesses.iter().find(|h| h.id == pick.harness)?;
        Some((harness, harness.models.iter().find(|m| m.id == pick.model)?))
    }
}

impl Model {
    /// This model, as hard at work as `effort` when it knows that word.
    fn pick(&self, harness: &str, effort: &str) -> Pick {
        let effort = if self.efforts.iter().any(|e| e.0 == effort) { effort } else { &self.usual };
        Pick { harness: harness.into(), model: self.id.clone(), effort: effort.into() }
    }
}

pub struct Draft {
    post: Post,
    prompt: TextEdit,
    pick: Pick,
    /// The owner chose it here, so news of what was picked elsewhere doesn't change it.
    chosen: bool,
    pub picking: bool,
    /// The order on its way, by name, and until when to wait for its chat.
    sending: Option<(String, f64)>,
    failed: String,
}

/// How long a chat may take to start. A line that dropped is back well before.
const WAIT: f64 = 30.0;

/// The address that opens a chat (`ENVIRONMENT/THREAD`) in the T3 Code app: the one its "Copy link" gives.
fn address(chat: &str) -> Option<String> {
    let (place, thread) = chat.split_once('/').filter(|(p, t)| !p.is_empty() && !t.is_empty())?;
    let safe = |part: &str| part.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    Some(format!("https://app.t3.codes/threads/{}/{}", safe(place), safe(thread)))
}

impl Remote {
    pub(super) fn draft(&mut self) {
        let Some(post) = self.status.post.clone() else { return };
        self.draft = Some(Draft { post, prompt: TextEdit::new(""), pick: self.menu.pick.clone(), chosen: false, picking: false, sending: None, failed: String::new() });
        self.send("t3");
        self.prepare();
    }

    /// Has the computer get T3 ready while the owner types. Nothing is sent by it.
    fn prepare(&mut self) {
        let Some(draft) = self.draft.as_ref().filter(|d| self.menu.find(&d.pick).is_some()) else { return };
        let order = serde_json::json!({"id": draft.post.id, "pick": draft.pick});
        self.send(format!("draft {order}"));
    }

    pub(super) fn offer(&mut self, menu: Menu) {
        self.menu = menu;
        let Some(draft) = self.draft.as_mut().filter(|d| !d.chosen && d.sending.is_none() && d.pick != self.menu.pick) else { return };
        draft.pick = self.menu.pick.clone();
        self.prepare();
    }

    fn choose(&mut self, pick: Pick) { if let Some(d) = &mut self.draft { (d.pick, d.chosen) = (pick, true); d.failed.clear(); } }

    fn picked(&mut self) {
        if let Some(d) = &mut self.draft { d.picking = false; }
        self.prepare();
    }

    /// Back, or the cross: out of the menu, else out of the sheet. What was sent stays sent.
    pub(super) fn leave_draft(&mut self) {
        if self.draft.as_ref().is_some_and(|d| d.picking) { return self.picked(); }
        if self.draft.take_if(|d| d.sending.is_none()).is_some() { return self.send("draft"); }
        self.stay();
    }

    /// The owner went elsewhere before the chat was there: it must not pull them out of that later.
    pub(super) fn stay(&mut self) {
        if self.draft.take_if(|d| d.sending.is_some()).is_some() { self.say("Sent. T3 tells you when it's ready"); }
    }

    fn send_draft(&mut self, open: bool, tx: &mut Tx) {
        let Some(draft) = self.draft.as_mut().filter(|d| d.sending.is_none()) else { return };
        let n = format!("{}-{}", self.name, self.marked + 1);
        let mut order = serde_json::json!({"id": draft.post.id, "prompt": draft.prompt.text.trim().chars().take(4000).collect::<String>(), "n": n});
        if self.menu.find(&draft.pick).is_some() { order["pick"] = serde_json::json!(draft.pick); self.menu.pick = draft.pick.clone(); }
        (draft.sending, draft.failed) = (Some((n, f64::INFINITY)), String::new());
        let id = draft.post.id.clone();
        self.act(format!("share {order}"));
        if let Some(p) = self.status.post.as_mut().filter(|p| p.id == id) { p.shared = true; }
        if open { return tx.animated(); }
        self.show_off("share", tx);
        self.stay();
    }

    /// Opens the chat that was waited for once the computer says where it is, or says why there is none.
    pub(super) fn open_chat(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let Some(draft) = &mut self.draft else { return false };
        let Some((n, until)) = &mut draft.sending else { return false };
        if *until == f64::INFINITY { *until = clock + WAIT; }
        let truth = self.truth.as_ref().map(|t| &t.0).filter(|t| t.ordered.0 == *n);
        let Some(truth) = truth else {
            if clock < *until { tx.wake_at(*until); return false; }
            (draft.sending, draft.failed) = (None, "No answer from the computer. Look in T3 Code before you send it again".into());
            return true;
        };
        let (_, worked, chat) = truth.ordered.clone();
        if !worked {
            (draft.sending, draft.failed) = (None, truth.note.clone());
            self.prepare();
            tx.haptic(Haptic::Notify(rune::HapticOutcome::Error));
            return true;
        }
        if self.shown && let Some(at) = address(&chat) { let _ = tx.open_url(&at); self.draft = None; self.say("Sent"); } else { self.stay(); }
        true
    }
}

pub fn sheet(s: &Remote, draft: &Draft, w: f32, h: f32, keyboard: f32) -> El {
    let (post, inner, room, busy) = (&draft.post, w - 44.0, h - keyboard, draft.sending.is_some());
    let top = row().w(w).h(52.0).items_center().justify_between().child(title("Send to T3"))
        .child(glyph(s, "cancel", "Close", &icons::CLOSE, (52.0, 52.0), |s, _| s.leave_draft()));
    let find = col().w(w).padding(22.0).gap(8.0).radius(28.0).continuous_corners().fill(card())
        .radial_gradient([0.5, -0.1], [w * 1.1, 200.0], [(0.0, card().mix(teal(), 0.3)), (1.0, card())])
        .child(heading(post.author.clone()).w(inner).truncate())
        .child(small(format!("@{}", post.handle), dim()).w(inner).truncate())
        .children((!post.text.is_empty()).then(|| body(post.text.clone(), ink().alpha(0.88)).w(inner).wrap().max_lines(3)));
    let before = address(&post.chat).map(|at| surface(press("chat", "Open its chat in T3 Code", move |s, tx| { let _ = tx.open_url(&at); s.leave_draft(); }), raised())
        .size(w, 54.0).radius(20.0).child(row().items_center().gap(10.0).child(icon(&icons::THREAD, 20.0).color(teal())).child(label("Open its chat", ink()))));
    let input = text_input(&draft.prompt, TextStyle::new(17.0, 500.0).lh(24.0))
        .on_edit(|s: &mut Remote| s.draft.as_mut().map_or(&mut s.typed, |d| &mut d.prompt))
        .key("prompt").label("What should it look into?").placeholder("What should it look into? (optional)", dim())
        .color(ink()).w(w).h(if room > 520.0 { 128.0 } else { 104.0 }).px(18.0).py(16.0).radius(24.0).fill(raised());
    let to = s.menu.find(&draft.pick).map(|(harness, model)| {
        let effort = model.efforts.iter().find(|e| e.0 == draft.pick.effort).map_or(String::new(), |e| format!(", thinking: {}", e.1.to_lowercase()));
        surface(press("to", "Harness and model", move |s, _| if let Some(d) = &mut s.draft { d.picking = d.sending.is_none(); }), raised()).size(w, 66.0).radius(22.0)
            .child(row().w(w - 36.0).items_center().justify_between()
                .child(col().w(w - 66.0).gap(3.0).child(static_label(model.name.clone(), ink()).truncate()).child(small(format!("{}{effort}", harness.name), dim()).truncate()))
                .child(icon(&icons::RIGHT, 18.0).color(dim())))
    });
    let hint = if draft.failed.is_empty() { body("Leave it empty and it checks the claims, looks up everything mentioned, GitHub included, and tells you if it's useful.", dim()) }
        else { body(draft.failed.clone(), orange()) };
    let (quiet, open) = ((w - GAP) * 0.3, (w - GAP) * 0.7);
    let send = surface(press("send", "Send and stay here", |s, tx| s.send_draft(false, tx)), raised()).size(quiet, 60.0).radius(22.0)
        .child(label("Send", if busy { dim() } else { ink() }));
    let words = if busy { row().items_center().gap(10.0).child(turning(&icons::REFRESH, 20.0, black())).child(label("Starting the chat", black())) }
        else { row().items_center().gap(10.0).child(icon(&icons::SEND_ON, 20.0).color(black())).child(label("Send and open", black())) };
    let go = press("send open", "Send and open the chat in T3 Code", |s, tx| s.send_draft(true, tx)).size(open, 60.0).radius(22.0)
        .fill(if busy { teal().mix(black(), 0.35) } else { teal() }).press_fill(teal().mix(black(), 0.25)).child(words);
    col().w(w).h(room).gap(14.0).child(top).children((room > 690.0).then_some(find)).children(before.filter(|_| room > 480.0)).child(input).children(to)
        .children((room > 440.0 || !draft.failed.is_empty()).then(|| hint.font(TextStyle::new(14.0, 500.0).lh(20.0)).w(w - 12.0).h(60.0).wrap()))
        .child(row().w(w).gap(GAP).child(send).child(go))
}

/// The harnesses, the models of the one picked, and how hard the model thinks.
pub fn picker(s: &Remote, draft: &Draft, w: f32, h: f32) -> El {
    let top = row().w(w).h(52.0).items_center().justify_between().child(title("Send it to"))
        .child(glyph(s, "picked", "Done", &icons::CHECK, (52.0, 52.0), |s, _| s.picked()));
    let Some((harness, model)) = s.menu.find(&draft.pick) else { return col().w(w).h(h).child(top) };
    let names: Vec<String> = s.menu.harnesses.iter().map(|h| h.name.clone()).collect();
    let kinds = choose("harness", (w, 54.0), &names, s.menu.harnesses.iter().position(|h| h.id == harness.id), |s, i| {
        let (Some(h), Some(d)) = (s.menu.harnesses.get(i), &s.draft) else { return };
        // The model picked last, when it is one of this harness.
        let known = h.models.iter().find(|m| h.id == s.menu.pick.harness && m.id == s.menu.pick.model);
        let pick = known.unwrap_or(&h.models[0]).pick(&h.id, &d.pick.effort);
        if h.id != d.pick.harness { s.choose(pick); }
    });
    let mut list = col().w(w).radius(26.0).continuous_corners().fill(card()).padding(8.0).gap(4.0);
    for m in &harness.models {
        let (on, pick) = (m.id == model.id, m.pick(&harness.id, &draft.pick.effort));
        let tick = if on { icon(&icons::CHECK, 18.0).color(green()) } else { el().size(18.0, 18.0) };
        list = list.child(press(format!("model {}", m.id), m.name.clone(), move |s, _| s.choose(pick.clone())).size(w - 16.0, 54.0).radius(19.0)
            .fill(if on { raised() } else { card() }).press_fill(raised())
            .child(row().w(w - 48.0).items_center().gap(12.0).child(tick).child(static_label(m.name.clone(), ink()).truncate())));
    }
    let efforts: Vec<String> = model.efforts.iter().map(|e| if e.1 == "Extra High" { "Extra".into() } else { e.1.clone() }).collect();
    let thinking = (efforts.len() > 1).then(|| col().w(w).gap(10.0).child(small("How hard it thinks", dim()).pl(8.0))
        .child(choose("effort", (w, 54.0), &efforts, model.efforts.iter().position(|e| e.0 == draft.pick.effort), |s, i| {
            let Some(d) = &s.draft else { return };
            let Some(effort) = s.menu.find(&d.pick).and_then(|(_, m)| m.efforts.get(i)) else { return };
            let pick = Pick { effort: effort.0.clone(), ..d.pick.clone() };
            s.choose(pick);
        })));
    let below = if thinking.is_some() { 82.0 + 18.0 } else { 0.0 };
    let space = h - 52.0 - 54.0 - 36.0 - below;
    let tall = harness.models.len() as f32 * 58.0 + 12.0;
    let models = if tall > space { col().key(format!("models {}", harness.id)).w(w).h(space).radius(26.0).clip_rounded(26.0).scroll(ScrollSpec::default()).child(list) } else { list };
    col().w(w).h(h).gap(18.0).child(top).child(kinds).child(models).children(thinking)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_chat_has_the_address_t3_gives_it() {
        assert_eq!(address("c22e-54/mcp:launch:a.b").as_deref(), Some("https://app.t3.codes/threads/c22e-54/mcp%3Alaunch%3Aa%2Eb"));
        assert_eq!((address(""), address("x/"), address("/x")), (None, None, None));
    }

    #[test]
    fn another_model_keeps_the_effort_it_knows() {
        let m = Model { id: "m".into(), name: "M".into(), usual: "medium".into(), efforts: ["low", "medium"].map(|e| (e.to_owned(), e.to_owned())).to_vec() };
        assert_eq!((m.pick("h", "low").effort, m.pick("h", "xhigh").effort), ("low".into(), "medium".into()));
    }
}
