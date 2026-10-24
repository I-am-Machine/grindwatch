//! Starts a program on the top quarter of the processors, rustc at idle priority and
//! anything else (test programs, `cargo run`) below normal, and waits for it.
//!
//! On the server PC every cargo run goes through it (rustc-wrapper and test runner in
//! `C:\Users\benit\Desktop\Grindwatch\.cargo\config.toml`, which covers every checkout, worktree
//! and release copy in that folder): rustc, the linker it starts and the test programs inherit
//! both. The game clients in the background run at idle priority themselves (only the client in
//! front runs at normal), so a build of the sessions at normal or below normal priority took all
//! 16 threads from them and every client lagged (24.10.2026: 60 to 100 % CPU for minutes at a
//! time while two or three sessions built and tested; game pictures stuck for more than 0.8 s
//! 20 to 51 times a minute instead of about 3). Without builds the clients, the tracker and
//! Windows keep about 6 of the 16 threads busy; on the lower half (4 cores) that left no room and
//! they spilled onto the build half, where idle builds stand level with them. With 3 of the 8
//! cores for the builds (1.3.250) it was still not enough: from 11:30 on, while the sessions built
//! and tested, the PC ran at 70 to 76 % instead of 37 to 43 % before, and all clients stuck
//! together 43 to 63 times per half hour instead of 0 to 5. Nights the clients, the tracker and
//! Windows keep 6 cores busy on their own, and two threads of one core slow each other, so 5
//! cores were too few. Now the builds get 2 of the 8 cores (threads 12 to 15) and the other 6
//! stay free. On those 2 the tests go before the compilers: the market tests run the tracker
//! against pictures on the clock and missed an item window at idle priority beside two builds
//! (1.3.249 attempt, 12:03).
//!
//! Built once with `rustc -O -o C:\Users\benit\Desktop\Grindwatch\.cargo\lowprio.exe tools/lowprio.rs`.

use std::process::{exit, Command};

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn SetPriorityClass(process: isize, class: u32) -> i32;
    fn GetProcessAffinityMask(process: isize, mine: *mut usize, system: *mut usize) -> i32;
    fn SetProcessAffinityMask(process: isize, mask: usize) -> i32;
}

const IDLE_PRIORITY_CLASS: u32 = 0x40;
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;

/// Idle for the compiler (cargo starts it through here as rustc-wrapper), below normal otherwise.
fn class_for(program: &std::path::Path) -> u32 {
    let rustc = program.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("rustc"));
    if rustc { IDLE_PRIORITY_CLASS } else { BELOW_NORMAL_PRIORITY_CLASS }
}

/// The top quarter of the processors in `system`, an even number so both threads of a core go
/// together (all of them below four).
fn build_share(system: usize) -> usize {
    let bits: Vec<usize> = (0..usize::BITS as usize).filter(|b| system >> b & 1 == 1).collect();
    if bits.len() < 4 {
        return system;
    }
    let take = (bits.len() / 4 & !1).max(2);
    bits[bits.len() - take..].iter().fold(0, |m, b| m | 1 << b)
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(program) = args.next() else {
        eprintln!("lowprio: Programm fehlt");
        exit(2);
    };
    unsafe {
        let me = GetCurrentProcess();
        SetPriorityClass(me, class_for(std::path::Path::new(&program)));
        let (mut mine, mut system) = (0usize, 0usize);
        if GetProcessAffinityMask(me, &mut mine, &mut system) != 0 && system != 0 {
            SetProcessAffinityMask(me, build_share(system));
        }
    }
    match Command::new(&program).args(args).status() {
        Ok(status) => exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("lowprio: {} startet nicht: {}", program.to_string_lossy(), e);
            exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{build_share, class_for, BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS};
    use std::path::Path;

    #[test]
    fn the_compiler_waits_behind_the_tests() {
        assert_eq!(class_for(Path::new(r"C:\Users\x\.rustup\toolchains\stable\bin\rustc.exe")), IDLE_PRIORITY_CLASS);
        assert_eq!(class_for(Path::new("rustc")), IDLE_PRIORITY_CLASS);
        assert_eq!(class_for(Path::new(r"C:\t\debug\deps\market_exe-c1a3.exe")), BELOW_NORMAL_PRIORITY_CLASS);
    }

    #[test]
    fn takes_the_top_quarter() {
        assert_eq!(build_share(0xFFFF), 0xF000);
        assert_eq!(build_share(0xFF), 0xC0);
        assert_eq!(build_share(0xFFF), 0xC00);
        assert_eq!(build_share(0b111), 0b111);
    }
}
