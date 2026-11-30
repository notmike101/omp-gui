use std::env;
use std::io::{self, BufRead, Write};
use std::process::Command;
use std::thread;
use std::time::Duration;

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["descendant"] {
        thread::sleep(Duration::from_secs(60));
        return Ok(());
    }
    assert_eq!(args[..2], ["--mode", "rpc-ui"]);
    #[cfg(windows)]
    if args[2] == "--session=broken-stdin" || args[2] == "--session=early-stdout" {
        let input = args[2] == "--session=broken-stdin";
        let handle = if input { -10_i32 } else { -11_i32 };
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(kind: u32) -> *mut std::ffi::c_void;
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        if !input {
            println!(r#"{{"type":"closing-stdout"}}"#);
        }
        // SAFETY: the fixture owns these process-local standard handles.
        assert_ne!(unsafe { CloseHandle(GetStdHandle(handle as u32)) }, 0);
        if input {
            println!(r#"{{"type":"will-not-read"}}"#);
        }
        thread::sleep(Duration::from_secs(60));
        return Ok(());
    }
    let input = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    if args.get(2).is_some_and(|arg| arg == "--session=hold") {
        let mut descendant = Command::new(env::current_exe()?)
            .arg("descendant")
            .spawn()?;
        writeln!(stdout, r#"{{"type":"pid","pid":{}}}"#, descendant.id())?;
        descendant.wait()?;
        return Ok(());
    }
    assert_eq!(args[2], "--session=synthetic-session");
    assert!(args[3].starts_with("--add-dir=") && args[3].ends_with("extra root"));
    assert!(env::current_dir()?.ends_with("the cwd"));

    eprintln!(r#"{{"type":"diagnostic","text":"synthetic stderr"}}"#);
    eprintln!("{}", "fixture stderr data\n".repeat(6000));
    writeln!(stdout, r#"{{"type":"ready","protocolVersion":1}}"#)?;
    for line in input.lines() {
        let line = line?;
        if line == r#"{"type":"end"}"# {
            writeln!(stdout, "not JSON")?;
            stdout.write_all(&[b'x'; 4096].repeat(257))?;
            writeln!(stdout)?;
            stdout.write_all(b" \t\r\n{\"type\":\"last\"}\r\n{\"type\":")?;
            return Ok(());
        }
        writeln!(stdout, "{line}")?;
    }
    Ok(())
}
