//! 输入跟踪与气泡交互状态机（纯逻辑，不依赖 Win32）。
//!
//! 定长 128 字符缓冲，不保存历史。事件由平台层（键盘/鼠标/焦点/IME）翻译后送入，
//! 返回 `Transition` 告诉平台层：是否吞键、是否插入、是否显示/关闭气泡。

use crate::calc::{self, CalcError, FixedStr};

pub const MAX_LEN: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payload {
    Success(FixedStr),
    Error(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// 可打印字符（含 `=`、字母、运算符、空白等，由键盘布局翻译得到）。
    Char(char),
    /// 空格键按下（气泡激活时作为确认键）。
    Space,
    /// Tab 键：非气泡状态下记为空白，气泡激活时按“其他按键”关闭。
    Tab,
    Backspace,
    Escape,
    /// 清空缓冲并关闭气泡：方向键/Home/End/Delete、Ctrl/Alt/Win、鼠标点击、
    /// 前台窗口变化、IME 组合输入、暂停等。
    Clear,
    /// 其他按键：气泡激活时关闭气泡并清空缓冲，然后正常放行。
    OtherKey,
    /// 左键点击气泡。
    ClickBubble,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    /// 是否吞掉该按键（不传给目标应用）。
    pub swallow: bool,
    /// 是否把按键放行给目标应用（仅对按键事件有意义）。
    pub pass: bool,
    /// 需要关闭当前气泡（不插入）。
    pub hide: bool,
    /// 需要显示气泡。
    pub show: Option<Payload>,
    /// 需要把结果插入到目标应用并关闭气泡。
    pub insert: Option<FixedStr>,
}

impl Transition {
    const fn empty() -> Self {
        Transition {
            swallow: false,
            pass: false,
            hide: false,
            show: None,
            insert: None,
        }
    }
}

pub struct Session {
    buf: [char; MAX_LEN],
    len: usize,
    /// 缓冲曾因超过 128 字符而丢弃最旧字符。
    dropped: bool,
    bubble: Option<Payload>,
}

impl Session {
    pub const fn new() -> Self {
        Session {
            buf: ['\0'; MAX_LEN],
            len: 0,
            dropped: false,
            bubble: None,
        }
    }

    pub fn buffer(&self) -> &[char] {
        &self.buf[..self.len]
    }

    pub fn bubble(&self) -> Option<Payload> {
        self.bubble
    }

    pub fn is_bubble_active(&self) -> bool {
        self.bubble.is_some()
    }

    pub fn clear_buffer(&mut self) {
        self.len = 0;
        self.dropped = false;
    }

    pub fn clear_all(&mut self) {
        self.clear_buffer();
        self.bubble = None;
    }

    /// 开发用 `--demo`：不经过输入直接设置气泡内容。
    pub fn set_bubble(&mut self, payload: Payload) {
        self.bubble = Some(payload);
    }

    /// Seed the tracking buffer with the exact text that was actually inserted
    /// into the target window after a successful result insert, so continued
    /// typing continues the calculation (insert `1` after `7/7=`, then `-1=`
    /// evaluates `1-1` -> `0`, matching what is now on screen).
    ///
    /// The platform layer must call this only when the insert really succeeded
    /// (see `WM_INSERT` in `main.rs`): `activate` already cleared the buffer, so
    /// a failed insert leaves it empty -- no phantom continuation when nothing
    /// was inserted on screen. Input goes through the same 128-char rolling
    /// `push` as typed characters; a result is at most 48 chars, so it fits.
    pub fn seed_buffer(&mut self, text: &str) {
        self.clear_buffer();
        for c in text.chars() {
            self.push(c);
        }
    }

    fn push(&mut self, c: char) {
        if self.len == MAX_LEN {
            // 丢弃最旧字符，保留最近 128 个
            self.buf.copy_within(1..MAX_LEN, 0);
            self.len = MAX_LEN - 1;
            self.dropped = true;
        }
        self.buf[self.len] = c;
        self.len += 1;
    }

    fn pop(&mut self) {
        if self.len > 0 {
            self.len -= 1;
        }
    }

    fn close_and_clear(&mut self, t: &mut Transition) {
        if self.bubble.take().is_some() {
            t.hide = true;
        }
        self.clear_buffer();
    }

    pub fn on_event(&mut self, ev: Event) -> Transition {
        let mut t = Transition::empty();
        match ev {
            Event::Char(c) => {
                // 气泡激活期间的其他字符：先关闭气泡并清空旧缓冲，再把该字符当作新输入。
                if self.bubble.is_some() {
                    self.close_and_clear(&mut t);
                }
                t.pass = true;
                if c == '=' {
                    self.trigger_equals(&mut t);
                } else {
                    self.push(c);
                }
            }
            Event::Space => {
                if self.bubble.is_some() {
                    t.swallow = true;
                    t.pass = false;
                    self.activate(&mut t);
                } else {
                    self.push(' ');
                    t.pass = true;
                }
            }
            Event::Tab => {
                if self.bubble.is_some() {
                    self.close_and_clear(&mut t);
                } else {
                    self.push(' ');
                }
                t.pass = true;
            }
            Event::Backspace => {
                if self.bubble.is_some() {
                    self.close_and_clear(&mut t);
                } else {
                    self.pop();
                }
                t.pass = true;
            }
            Event::Escape => {
                self.close_and_clear(&mut t);
                t.pass = true;
            }
            Event::Clear => {
                self.close_and_clear(&mut t);
                t.pass = true;
            }
            Event::OtherKey => {
                self.close_and_clear(&mut t);
                t.pass = true;
            }
            Event::ClickBubble => {
                if self.bubble.is_some() {
                    t.swallow = true;
                    self.activate(&mut t);
                }
            }
        }
        t
    }

    /// Keyboard paste (Ctrl+V / Ctrl+Shift+V / Shift+Insert): feed pasted text into
    /// the buffer as if it were typed, with paste-specific semantics:
    /// - An active bubble is closed first (no insert), then the text becomes the new
    ///   buffer content, like any other continuing input.
    /// - Printable characters are appended like `Event::Char`, except that `=` never
    ///   triggers evaluation here; a pasted `=` only acts as a backtrack boundary later.
    /// - `\r` / `\n` clear the buffer like a typed Enter (only the last line is kept);
    ///   `\t` is appended as a space like a typed Tab; other control characters are
    ///   skipped (typed input cannot produce them).
    /// - The 128-char rolling buffer and the "expression too long" rule apply as with
    ///   typed input.
    /// - Empty text does nothing.
    pub fn on_paste(&mut self, text: &str) -> Transition {
        let mut t = Transition::empty();
        if text.is_empty() {
            return t;
        }
        if self.bubble.is_some() {
            self.close_and_clear(&mut t);
        }
        for c in text.chars() {
            match c {
                '\r' | '\n' => self.clear_buffer(),
                '\t' => self.push(' '),
                c if c.is_control() => {}
                c => self.push(c),
            }
        }
        t.pass = true;
        t
    }

    /// 按空格或点击气泡：成功则取出结果并关闭清空，错误只关闭清空。
    fn activate(&mut self, t: &mut Transition) {
        if let Some(payload) = self.bubble.take() {
            t.hide = true;
            if let Payload::Success(r) = payload {
                t.insert = Some(r);
            }
        }
        self.clear_buffer();
    }

    fn trigger_equals(&mut self, t: &mut Transition) {
        let expr = calc::extract_expression(&self.buf[..self.len]);
        if expr.is_empty() {
            return;
        }
        let truncated = self.dropped && expr.as_ptr() == self.buf.as_ptr();
        let payload = if truncated {
            Payload::Error(CalcError::TooLong.message())
        } else {
            match calc::evaluate(expr) {
                Ok(r) => Payload::Success(r),
                Err(e) => Payload::Error(e.message()),
            }
        };
        self.bubble = Some(payload);
        t.show = Some(payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(s: &mut Session, text: &str, out: &mut Vec<Transition>) {
        for c in text.chars() {
            out.push(s.on_event(Event::Char(c)));
        }
    }

    fn success(s: &str) -> Payload {
        Payload::Success(FixedStr::from_ascii(s))
    }

    fn error(msg: &'static str) -> Payload {
        Payload::Error(msg)
    }

    #[test]
    fn equals_shows_bubble_and_passes_through() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*4", &mut out);
        assert!(out.iter().all(|t| t.pass && t.show.is_none()));
        let t = s.on_event(Event::Char('='));
        assert!(t.pass, "= 必须透传给目标应用");
        assert!(!t.swallow);
        assert_eq!(t.show, Some(success("12")));
        assert_eq!(s.bubble(), Some(success("12")));
        assert_eq!(t.insert, None);
        // 触发用的 '=' 不进入缓冲
        assert_eq!(s.buffer().last(), Some(&'4'));
    }

    #[test]
    fn empty_backtrack_no_bubble() {
        let mut s = Session::new();
        let t = s.on_event(Event::Char('='));
        assert!(t.pass && t.show.is_none() && !t.hide);
        assert!(!s.is_bubble_active());

        let mut out = Vec::new();
        feed(&mut s, "abc", &mut out);
        let t = s.on_event(Event::Char('='));
        assert!(t.show.is_none());
        assert!(!s.is_bubble_active());

        // 仅空白同样不弹
        let mut s = Session::new();
        for _ in 0..3 {
            s.on_event(Event::Space);
        }
        let t = s.on_event(Event::Char('='));
        assert!(t.show.is_none());
        assert!(!s.is_bubble_active());
    }

    #[test]
    fn space_inserts_success_and_clears() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_event(Event::Space);
        assert!(t.swallow && !t.pass);
        assert_eq!(t.insert, Some(FixedStr::from_ascii("12")));
        assert!(t.hide);
        assert_eq!(s.bubble(), None);
        assert!(s.buffer().is_empty(), "插入后应清空缓冲");
        // 下一次输入重新开始，不拼旧内容
        let mut out = Vec::new();
        feed(&mut s, "1/3=", &mut out);
        let t = s.on_event(Event::Space);
        assert_eq!(t.insert, Some(FixedStr::from_ascii("0.33333")));
    }

    #[test]
    fn space_on_error_closes_without_insert() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "1/0=", &mut out);
        assert_eq!(s.bubble(), Some(error("除数不能为 0")));
        let t = s.on_event(Event::Space);
        assert!(t.swallow && !t.pass);
        assert!(t.hide);
        assert_eq!(t.insert, None, "错误气泡按空格只关闭不插入");
        assert_eq!(s.bubble(), None);
        assert!(s.buffer().is_empty());
    }

    #[test]
    fn click_bubble_success_and_error() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "2^3=", &mut out);
        let t = s.on_event(Event::ClickBubble);
        assert_eq!(t.insert, Some(FixedStr::from_ascii("8")));
        assert!(t.hide);
        assert_eq!(s.bubble(), None);
        assert!(s.buffer().is_empty());

        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3+=", &mut out);
        assert_eq!(s.bubble(), Some(error("表达式不完整")));
        let t = s.on_event(Event::ClickBubble);
        assert_eq!(t.insert, None);
        assert!(t.hide);
        assert_eq!(s.bubble(), None);
        assert!(s.buffer().is_empty());
        // 无气泡时点击无效果
        let t = s.on_event(Event::ClickBubble);
        assert_eq!(t, Transition::empty());
    }

    #[test]
    fn escape_and_other_keys_close_without_insert() {
        // Esc
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_event(Event::Escape);
        assert!(t.pass && !t.swallow);
        assert!(t.hide);
        assert_eq!(t.insert, None);
        assert!(s.buffer().is_empty());

        // 字母：关闭气泡，但放行且作为新缓冲内容
        let mut s = Session::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_event(Event::Char('a'));
        assert!(t.pass && !t.swallow && t.hide);
        assert_eq!(t.show, None);
        assert_eq!(t.insert, None);
        assert_eq!(s.bubble(), None);
        assert_eq!(s.buffer(), &['a']);
        let t = s.on_event(Event::Char('='));
        assert!(t.show.is_none(), "字母后的 = 回溯为空，不弹");

        // 数字：关闭气泡后作为新输入
        let mut s = Session::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_event(Event::Char('5'));
        assert!(t.pass && t.hide);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("5")));

        // 其他按键
        let mut s = Session::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_event(Event::OtherKey);
        assert!(t.pass && t.hide && t.insert.is_none());
        assert!(s.buffer().is_empty());
    }

    #[test]
    fn double_equals_closes_then_no_bubble() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*4", &mut out);
        let t1 = s.on_event(Event::Char('='));
        assert_eq!(t1.show, Some(success("12")));
        let t2 = s.on_event(Event::Char('='));
        assert!(t2.pass);
        assert!(t2.hide, "第二个 = 关闭旧气泡");
        assert_eq!(t2.show, None, "清空后不再弹气泡");
        assert_eq!(t2.insert, None);
        assert!(!s.is_bubble_active());
        assert!(s.buffer().is_empty());
    }

    #[test]
    fn backspace_deletes_last_char() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*45", &mut out);
        let t = s.on_event(Event::Backspace);
        assert!(t.pass && !t.hide);
        assert_eq!(s.buffer(), &['3', '*', '4']);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("12")));

        // 空缓冲退格不出错
        let mut s = Session::new();
        s.on_event(Event::Backspace);
        assert!(s.buffer().is_empty());
    }

    #[test]
    fn clear_events_reset_buffer() {
        for ev in [Event::Clear, Event::Escape, Event::OtherKey] {
            let mut s = Session::new();
            let mut out = Vec::new();
            feed(&mut s, "3*4", &mut out);
            let t = s.on_event(ev);
            assert!(t.pass, "事件应放行: {ev:?}");
            assert!(!t.hide);
            assert!(s.buffer().is_empty(), "缓冲应清空: {ev:?}");
            let t = s.on_event(Event::Char('='));
            assert!(t.show.is_none(), "清空后 = 不弹: {ev:?}");
        }
        // Tab 在非气泡状态记为空白
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3", &mut out);
        s.on_event(Event::Tab);
        feed(&mut s, "+4", &mut out);
        s.on_event(Event::Space);
        feed(&mut s, "*2", &mut out);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("11")));
    }

    #[test]
    fn clear_closes_active_bubble_without_insert() {
        for ev in [Event::Clear, Event::Escape, Event::OtherKey, Event::Tab, Event::Backspace] {
            let mut s = Session::new();
            let mut out = Vec::new();
            feed(&mut s, "3*4=", &mut out);
            let t = s.on_event(ev);
            assert!(t.pass, "{ev:?}");
            assert!(t.hide, "{ev:?} 应关闭气泡");
            assert_eq!(t.insert, None, "{ev:?} 不应插入");
            assert!(!s.is_bubble_active());
            assert!(s.buffer().is_empty());
        }
    }

    #[test]
    fn input_limit_128() {
        let mut s = Session::new();
        let mut out = Vec::new();
        let long: String = std::iter::repeat('1').take(130).collect();
        feed(&mut s, &long, &mut out);
        assert_eq!(s.buffer().len(), 128);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(error("表达式过长")));
        assert!(t.pass);
        assert_eq!(s.bubble(), Some(error("表达式过长")));
        // 刚好 128 字符不报“过长”
        let mut s = Session::new();
        let exact: String = format!("1{} ", "+0".repeat(63));
        assert_eq!(exact.chars().count(), 128);
        feed(&mut s, &exact, &mut out);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("1")));
    }

    #[test]
    fn overflow_is_error_not_hang() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "9999999999^99=", &mut out);
        assert_eq!(s.bubble(), Some(error("结果超出范围")));
    }

    #[test]
    fn x_as_boundary_and_multiply() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "box3*4=", &mut out);
        assert_eq!(s.bubble(), Some(success("12")));
        let mut s = Session::new();
        feed(&mut s, "2x3=", &mut out);
        assert_eq!(s.bubble(), Some(success("6")));
        let mut s = Session::new();
        feed(&mut s, "2x=", &mut out);
        assert!(!s.is_bubble_active());
    }

    #[test]
    fn space_while_hidden_is_tracked() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3", &mut out);
        let t = s.on_event(Event::Space);
        assert!(t.pass && !t.swallow);
        feed(&mut s, "* 4", &mut out);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("12")));
    }

    #[test]
    fn error_cases_from_task() {
        let cases = [
            ("1/0=", "除数不能为 0"),
            ("3+=", "表达式不完整"),
            ("(-1)^0.5=", "无法计算"),
            ("(2+3=", "括号不匹配"),
        ];
        for (input, msg) in cases {
            let mut s = Session::new();
            let mut out = Vec::new();
            feed(&mut s, input, &mut out);
            assert_eq!(s.bubble(), Some(error(msg)), "输入 {input}");
            assert_eq!(out.last().unwrap().show, Some(error(msg)));
        }
    }

    #[test]
    fn paste_then_multiplies() {
        // Paste 111, then type ×6= -> 666
        let mut s = Session::new();
        let t = s.on_paste("111");
        assert!(t.pass && !t.hide && t.show.is_none());
        let mut out = Vec::new();
        feed(&mut s, "×6=", &mut out);
        assert_eq!(s.bubble(), Some(success("666")));

        // Paste 111, then type *6= -> 666
        let mut s = Session::new();
        s.on_paste("111");
        let mut out = Vec::new();
        feed(&mut s, "*6=", &mut out);
        assert_eq!(s.bubble(), Some(success("666")));
    }

    #[test]
    fn paste_keeps_typed_prefix() {
        // Type 12+, paste 111, then type *6= -> 678
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "12+", &mut out);
        s.on_paste("111");
        feed(&mut s, "*6=", &mut out);
        assert_eq!(s.bubble(), Some(success("678")));
    }

    #[test]
    fn paste_equals_never_triggers() {
        let mut s = Session::new();
        let t = s.on_paste("3*4=");
        assert!(t.show.is_none() && !t.hide, "pasting = must not show a bubble");
        assert!(!s.is_bubble_active());
        assert_eq!(s.buffer(), &['3', '*', '4', '=']);
        // The pasted '=' is a plain boundary: a following '=' backtracks to nothing.
        let t = s.on_event(Event::Char('='));
        assert!(t.show.is_none());
        // Backtracking after a pasted '=' uses only what follows it.
        let mut s = Session::new();
        s.on_paste("12=34");
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("34")));
    }

    #[test]
    fn paste_newline_keeps_last_line() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "12+", &mut out);
        s.on_paste("111\n222");
        assert_eq!(s.buffer(), &['2', '2', '2']);
        feed(&mut s, "*2=", &mut out);
        assert_eq!(s.bubble(), Some(success("444")));

        // CRLF is treated as a single boundary.
        let mut s = Session::new();
        s.on_paste("5\r\n6");
        assert_eq!(s.buffer(), &['6']);
    }

    #[test]
    fn paste_tab_becomes_space_other_controls_skipped() {
        let mut s = Session::new();
        s.on_paste("1\t2\u{0001}3");
        assert_eq!(s.buffer(), &['1', ' ', '2', '3']);
    }

    #[test]
    fn paste_empty_is_noop() {
        let mut s = Session::new();
        let t = s.on_paste("");
        assert_eq!(t, Transition::empty());
        assert!(s.buffer().is_empty());

        // An empty paste must not disturb an active bubble either.
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_paste("");
        assert_eq!(t, Transition::empty());
        assert_eq!(s.bubble(), Some(success("12")));
    }

    #[test]
    fn paste_closes_active_bubble_without_insert() {
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_paste("5");
        assert!(t.hide && t.insert.is_none() && t.show.is_none());
        assert!(!s.is_bubble_active());
        assert_eq!(s.buffer(), &['5']);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("5")));
    }

    #[test]
    fn paste_respects_128_limit() {
        let mut s = Session::new();
        let long: String = std::iter::repeat('1').take(200).collect();
        s.on_paste(&long);
        assert_eq!(s.buffer().len(), 128);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(error("表达式过长")));
        // A trailing newline resets the buffer, so the tail alone is evaluable.
        let with_nl = format!("{long}\n7");
        let mut s = Session::new();
        s.on_paste(&with_nl);
        assert_eq!(s.buffer(), &['7']);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("7")));
    }

    // --- Continuation after a successful insert (v0.3.1) ---

    /// Helper: simulate a successful insert of `text` (platform layer calls
    /// `seed_buffer` only after `insert_text` returned true).
    fn insert_ok(s: &mut Session, text: &str) {
        s.seed_buffer(text);
    }

    #[test]
    fn continuation_after_inserted_result() {
        // 7/7= -> Space inserts 1 -> seed "1" -> -1= evaluates 1-1 -> 0
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "7/7=", &mut out);
        assert_eq!(s.bubble(), Some(success("1")));
        let t = s.on_event(Event::Space);
        assert_eq!(t.insert, Some(FixedStr::from_ascii("1")));
        insert_ok(&mut s, "1");
        assert_eq!(s.buffer(), &['1']);
        let mut out = Vec::new();
        feed(&mut s, "-1=", &mut out);
        assert_eq!(s.bubble(), Some(success("0")));

        // Insert 1, then type 5= -> 15 (matches screen text 7/7=15=)
        let mut s = Session::new();
        feed(&mut s, "7/7=", &mut out);
        s.on_event(Event::Space);
        insert_ok(&mut s, "1");
        feed(&mut s, "5=", &mut out);
        assert_eq!(s.bubble(), Some(success("15")));

        // Insert 1, then type +5= -> 6
        let mut s = Session::new();
        feed(&mut s, "7/7=", &mut out);
        s.on_event(Event::Space);
        insert_ok(&mut s, "1");
        feed(&mut s, "+5=", &mut out);
        assert_eq!(s.bubble(), Some(success("6")));
    }

    #[test]
    fn continuation_negative_and_decimal_seed() {
        // 1-2= inserts -1, then +5= evaluates -1+5 -> 4
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "1-2=", &mut out);
        assert_eq!(s.bubble(), Some(success("-1")));
        s.on_event(Event::Space);
        insert_ok(&mut s, "-1");
        feed(&mut s, "+5=", &mut out);
        assert_eq!(s.bubble(), Some(success("4")));

        // 1/3= inserts 0.33333, then *3= continues with the same calc result
        let mut s = Session::new();
        feed(&mut s, "1/3=", &mut out);
        let t = s.on_event(Event::Space);
        assert_eq!(t.insert, Some(FixedStr::from_ascii("0.33333")));
        insert_ok(&mut s, "0.33333");
        assert_eq!(s.buffer(), &['0', '.', '3', '3', '3', '3', '3']);
        feed(&mut s, "*3=", &mut out);
        // Assert against calc itself so the test tracks actual precision.
        let expr: Vec<char> = "0.33333*3".chars().collect();
        let expect = calc::evaluate(&expr).ok();
        assert_eq!(s.bubble(), expect.map(Payload::Success));
    }

    #[test]
    fn click_insert_seeds_continuation() {
        // 3*4= -> ClickBubble inserts 12 -> +2= evaluates 12+2 -> 14
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_event(Event::ClickBubble);
        assert_eq!(t.insert, Some(FixedStr::from_ascii("12")));
        insert_ok(&mut s, "12");
        feed(&mut s, "+2=", &mut out);
        assert_eq!(s.bubble(), Some(success("14")));
    }

    #[test]
    fn error_bubble_insert_keeps_old_behavior() {
        // 1/0= error bubble: Space closes without insert, buffer stays empty
        // (no seed), so -1= starts fresh and shows -1.
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "1/0=", &mut out);
        let t = s.on_event(Event::Space);
        assert_eq!(t.insert, None);
        assert!(s.buffer().is_empty());
        feed(&mut s, "-1=", &mut out);
        assert_eq!(s.bubble(), Some(success("-1")));
    }

    #[test]
    fn typing_without_insert_restarts_buffer() {
        // 7/7= then typing -1= directly (no Space / click): the Char event
        // closes the bubble and clears the old buffer, -1= -> -1 (unchanged).
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "7/7=", &mut out);
        assert_eq!(s.bubble(), Some(success("1")));
        feed(&mut s, "-1=", &mut out);
        assert_eq!(s.bubble(), Some(success("-1")));
    }

    #[test]
    fn failed_insert_leaves_buffer_empty() {
        // Insert reported failure (platform layer never calls seed_buffer):
        // the buffer stays empty (activate cleared it) and later input starts
        // fresh, so the tracker never claims a continuation that is not on
        // screen.
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "3*4=", &mut out);
        let t = s.on_event(Event::Space);
        assert_eq!(t.insert, Some(FixedStr::from_ascii("12")));
        // No seed_buffer call: simulated insert failure.
        assert!(s.buffer().is_empty());
        feed(&mut s, "5=", &mut out);
        assert_eq!(s.bubble(), Some(success("5")));
    }

    #[test]
    fn paste_after_seed_continues() {
        // Insert 1, then paste -1 (pasted text appends to the seeded buffer;
        // `=` inside pasted text stays a non-triggering boundary, unchanged),
        // then type = -> 1-1 -> 0.
        let mut s = Session::new();
        let mut out = Vec::new();
        feed(&mut s, "7/7=", &mut out);
        s.on_event(Event::Space);
        insert_ok(&mut s, "1");
        let t = s.on_paste("-1");
        assert!(t.pass && !t.hide && t.show.is_none());
        assert_eq!(s.buffer(), &['1', '-', '1']);
        let t = s.on_event(Event::Char('='));
        assert_eq!(t.show, Some(success("0")));
        assert_eq!(s.bubble(), Some(success("0")));
    }
}
