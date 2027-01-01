//! `assert_screen_snapshot!` makes the three decisions a TUI snapshot needs
//! (#253): settle, styles on, one instant — and still takes a `Screen`.

#![cfg(feature = "insta")]

use std::time::Duration;

use termlens::{Key, Screen, Terminal};

mod common;

fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(
        Terminal::builder()
            .size(30, 3)
            .timeout(Duration::from_secs(10)),
        steps,
    )
}

#[test]
fn a_terminal_is_settled_and_snapshotted_with_styles() -> termlens::Result<()> {
    let mut t = emit(&["--raw", r"\e[1mReady\e[0m later", "--wait"])?;
    let mut calls = 0;
    // An FnMut is borrowed mutably, as calling it needs, and handed back.
    let mut ready = |s: &Screen| {
        calls += 1;
        s.contains("later")
    };
    termlens::assert_screen_snapshot!(t, after = ready);
    assert!(ready(&t.screen()));
    assert!(calls > 1);
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("later"), styles = false);
    termlens::assert_screen_snapshot!(t);
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A snapshot, a key, a snapshot: the second shows what the key did, where it
/// showed the first picture again (#988). What the key does here is the echo
/// of the terminal itself, which no busy machine holds up.
#[test]
fn a_snapshot_after_a_key_is_not_the_one_from_before_it() -> termlens::Result<()> {
    let mut t = emit(&["> ", "--wait"])?;
    t.wait_until(|s| s.contains(">"))?;
    termlens::assert_screen_snapshot!(t, styles = false, @"
    size: 30x3  cursor: 0,2
    >
    ");
    t.send(Key::Char('x'))?;
    termlens::assert_screen_snapshot!(t, styles = false, @"
    size: 30x3  cursor: 0,3
    > x
    ");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn inline_snapshots_wait_and_honor_the_style_choice() -> termlens::Result<()> {
    let mut t = emit(&["--raw", r"\e[1mReady\e[0m", "--wait"])?;
    let needle = String::from("Ready");
    let ready = move |s: &Screen| s.contains(&needle);
    termlens::assert_screen_snapshot!(t, after = ready, @"
    size: 30x3  cursor: 0,5
    Ready



    styles:
    0: 0-4 bold
    ");
    termlens::assert_screen_snapshot!(t, after = ready, styles = false, @"
    size: 30x3  cursor: 0,5
    Ready
    ");
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("Ready"), @"
    size: 30x3  cursor: 0,5
    Ready



    styles:
    0: 0-4 bold
    ");
    let mut calls = 0;
    termlens::assert_screen_snapshot!(t, after = |s| {
        calls += 1;
        s.contains("Ready")
    }, styles = false, @"
    size: 30x3  cursor: 0,5
    Ready
    ");
    assert!(calls > 0);
    // The options in the other order, a name and a closure.
    termlens::assert_screen_snapshot!(t, styles = false, after = ready, @"
    size: 30x3  cursor: 0,5
    Ready
    ");
    termlens::assert_screen_snapshot!(t, styles = false, after = |s| {
        calls = 0;
        s.contains("Ready")
    }, @"
    size: 30x3  cursor: 0,5
    Ready
    ");
    assert_eq!(calls, 0);
    termlens::assert_screen_snapshot!(t.screen(), styles = false, @"
    size: 30x3  cursor: 0,5
    Ready
    ");
    termlens::assert_screen_snapshot!(t.screen(), @"
    size: 30x3  cursor: 0,5
    Ready



    styles:
    0: 0-4 bold
    ");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn a_named_predicate_is_borrowed_and_can_serve_again() -> termlens::Result<()> {
    fn fixed(screen: &Screen) -> bool {
        screen.contains("ready")
    }
    // A predicate passed on as `&mut dyn FnMut`, called again afterwards:
    // the parameter is reborrowed, so it needs no `mut` either.
    fn snapshot_through_dyn(
        t: &mut Terminal,
        pred: &mut dyn FnMut(&Screen) -> bool,
    ) -> termlens::Result<()> {
        termlens::assert_screen_snapshot!(t, after = pred, styles = false);
        assert!(pred(&t.screen()));
        Ok(())
    }

    let mut t = emit(&["ready", "--wait"])?;
    // #852: a binding that only reads needs no `mut`. It owns a String, so
    // it is not Copy, and two snapshots share it, as 0.11.11 allowed.
    let needle = String::from("ready");
    let ready = move |s: &Screen| s.contains(&needle);
    termlens::assert_screen_snapshot!(t, after = ready, styles = false);
    termlens::assert_screen_snapshot!(t, after = ready, styles = false);
    assert!(ready(&t.screen()));
    termlens::assert_screen_snapshot!(t, styles = false, after = fixed);
    let mut looks = 0;
    snapshot_through_dyn(&mut t, &mut |s| {
        looks += 1;
        s.contains("ready")
    })?;
    assert!(looks > 1);
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn a_screen_is_recorded_as_it_is_and_refuses_a_wait() -> termlens::Result<()> {
    fn fixed(screen: &Screen) -> bool {
        screen.contains("fixed")
    }

    let mut t = emit(&["fixed", "--wait"])?;
    t.wait_until(|s| s.contains("fixed"))?;
    let screen = t.screen();
    termlens::assert_screen_snapshot!(screen);
    termlens::assert_screen_snapshot!(t.screen(), styles = false);
    let refused: termlens::Result<()> = (|| {
        termlens::assert_screen_snapshot!(screen, after = fixed);
        Ok(())
    })();
    let err = refused.expect_err("a Screen is one instant already");
    assert!(
        err.to_string().contains("pass the Terminal instead"),
        "{err}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The macro waits for the caller, so its failed wait names the macro's line.
#[test]
fn a_failed_wait_names_the_line_of_the_macro() -> termlens::Result<()> {
    fn snapshot(t: &mut termlens::Terminal) -> (termlens::Result<()>, u32) {
        let line = line!() + 2;
        let result = (|| {
            termlens::assert_screen_snapshot!(t, after = |_| false);
            Ok(())
        })();
        (result, line)
    }

    let mut t = termlens::Terminal::builder()
        .timeout(std::time::Duration::from_millis(100))
        .args(["up", "--wait"])
        .spawn(common::fixture_bin("emit"))?;
    // Before that, a Windows console may not have started, and the message
    // has a note on it.
    t.wait_until_for(|s| s.contains("up"), std::time::Duration::from_secs(30))?;
    let (result, line) = snapshot(&mut t);
    let message = result.unwrap_err().to_string();
    let place = format!("`snapshot_after` never became true ({}:{line})", file!());
    assert!(message.contains(&place), "{place} is not in\n{message}");
    Ok(())
}
