//! 验收用例（公共 API 级别）：覆盖任务书列出的算式与状态机分支。

use equalcalc::calc::{evaluate, extract_expression, CalcError, FixedStr};
use equalcalc::tracker::{Event, Payload, Session};

fn eval_buffer(buf: &str) -> Result<String, CalcError> {
    let chars: Vec<char> = buf.chars().collect();
    let expr = extract_expression(&chars);
    if expr.is_empty() {
        return Err(CalcError::Empty);
    }
    evaluate(expr).map(|s| s.as_str().to_string())
}

fn session_show(input: &str) -> Option<Payload> {
    let mut s = Session::new();
    let mut last = None;
    for c in input.chars() {
        last = Some(s.on_event(Event::Char(c)));
    }
    last.and_then(|t| t.show)
}

fn session_payload(input: &str) -> Option<Payload> {
    let mut s = Session::new();
    for c in input.chars() {
        s.on_event(Event::Char(c));
    }
    s.bubble()
}

#[test]
fn valid_expressions_from_acceptance() {
    let cases = [
        ("3*4=", "12"),
        ("abc3*4=", "12"),
        ("2*3*4=", "24"),
        ("(2+3)*4=", "20"),
        ("0.1+0.2=", "0.3"),
        ("1/3=", "0.33333"),
        ("2^3=", "8"),
        ("2**3=", "8"),
        ("2×3=", "6"),
        ("2x3=", "6"),
        ("50%=", "0.5"),
        ("100*50%=", "50"),
        ("3 * 4 =", "12"),
        ("box3*4=", "12"),
        ("-5=", "-5"),
        ("2*-3=", "-6"),
        ("2^0.5=", "1.41421"),
        ("2^-1=", "0.5"),
    ];
    for (input, expected) in cases {
        // '=' 是触发键，不进入回溯缓冲
        let buf = input.strip_suffix('=').unwrap();
        assert_eq!(eval_buffer(buf).as_deref(), Ok(expected), "输入 {input}");
        assert_eq!(
            session_payload(input),
            Some(Payload::Success(FixedStr::from_ascii(expected))),
            "状态机输入 {input}"
        );
        assert!(session_show(input).is_some());
    }
}

#[test]
fn invalid_expressions_from_acceptance() {
    // 空回溯：不弹气泡
    assert_eq!(session_show("="), None);
    assert_eq!(session_show("abc="), None);
    assert_eq!(eval_buffer(""), Err(CalcError::Empty));
    assert_eq!(eval_buffer("abc"), Err(CalcError::Empty));

    // 错误气泡
    assert_eq!(eval_buffer("1/0"), Err(CalcError::DivByZero));
    assert_eq!(eval_buffer("3+"), Err(CalcError::Incomplete));
    assert_eq!(eval_buffer("(-1)^0.5"), Err(CalcError::Domain));
    assert_eq!(eval_buffer("(2+3"), Err(CalcError::UnbalancedParen));
    assert_eq!(eval_buffer("2+3)"), Err(CalcError::UnbalancedParen));
    assert_eq!(eval_buffer("9999999999^99"), Err(CalcError::Overflow));

    // 超长输入：状态机 128 上限
    let long = "1".repeat(131);
    let payload = session_payload(&format!("{long}="));
    assert_eq!(payload, Some(Payload::Error("表达式过长")));
    let long_expr = "1".repeat(129);
    assert_eq!(evaluate(&long_expr.chars().collect::<Vec<_>>()), Err(CalcError::TooLong));
}

#[test]
fn state_machine_acceptance_branches() {
    // 退格
    let mut s = Session::new();
    for c in "3*45".chars() {
        s.on_event(Event::Char(c));
    }
    s.on_event(Event::Backspace);
    assert!(s.on_event(Event::Char('=')).show == Some(Payload::Success(FixedStr::from_ascii("12"))));

    // 方向键 / Home / End / 鼠标点击 / 失焦 / Ctrl 等 → Clear 清空
    for ev in [Event::Clear, Event::Escape, Event::OtherKey] {
        let mut s = Session::new();
        for c in "3*4".chars() {
            s.on_event(Event::Char(c));
        }
        s.on_event(ev);
        assert!(!s.is_bubble_active());
        assert_eq!(s.on_event(Event::Char('=')).show, None);
    }

    // 连续两个 =
    let mut s = Session::new();
    for c in "3*4=".chars() {
        s.on_event(Event::Char(c));
    }
    assert!(s.is_bubble_active());
    let t = s.on_event(Event::Char('='));
    assert!(t.hide && t.show.is_none() && t.insert.is_none());
    assert!(!s.is_bubble_active());

    // 成功气泡：空格吞掉并插入
    let mut s = Session::new();
    for c in "3*4=".chars() {
        s.on_event(Event::Char(c));
    }
    let t = s.on_event(Event::Space);
    assert!(t.swallow);
    assert_eq!(t.insert, Some(FixedStr::from_ascii("12")));
    assert!(s.buffer().is_empty());

    // 错误气泡：空格只关闭
    let mut s = Session::new();
    for c in "1/0=".chars() {
        s.on_event(Event::Char(c));
    }
    let t = s.on_event(Event::Space);
    assert!(t.swallow && t.hide && t.insert.is_none());

    // 成功气泡：点击插入
    let mut s = Session::new();
    for c in "(2+3)*4=".chars() {
        s.on_event(Event::Char(c));
    }
    let t = s.on_event(Event::ClickBubble);
    assert_eq!(t.insert, Some(FixedStr::from_ascii("20")));
    assert!(t.hide);

    // 错误气泡：点击只关闭
    let mut s = Session::new();
    for c in "3+=".chars() {
        s.on_event(Event::Char(c));
    }
    let t = s.on_event(Event::ClickBubble);
    assert!(t.hide && t.insert.is_none());

    // 气泡期间按字母：关闭且放行
    let mut s = Session::new();
    for c in "3*4=".chars() {
        s.on_event(Event::Char(c));
    }
    let t = s.on_event(Event::Char('a'));
    assert!(t.pass && t.hide && t.insert.is_none());

    // 气泡期间按 Esc：关闭且放行
    let mut s = Session::new();
    for c in "3*4=".chars() {
        s.on_event(Event::Char(c));
    }
    let t = s.on_event(Event::Escape);
    assert!(t.pass && t.hide && t.insert.is_none());
}
