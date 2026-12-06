//! Prints the console's native GFX10 code of shader containers in SP3 syntax:
//! `cargo run -p miranda-shader --example sp3dump -- <file.cdxil> ...`
//! (the `.cdxil` files `VICTORY_SHADER_SAVE=<dir>` writes). One line per
//! instruction: its byte offset and its text.

use miranda_shader::{Container, FourCC, gfx10, native_programs};

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        eprintln!("usage: sp3dump <container.cdxil> ...");
        std::process::exit(2);
    }
    for path in paths {
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{path}: {e}");
                continue;
            }
        };
        let container = match Container::parse(&bytes) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{path}: not a container ({e})");
                continue;
            }
        };
        let Some(part) = container.part(FourCC::DXIL).or(container.part(FourCC::ACCC)) else {
            eprintln!("{path}: no DXIL or ACCC part");
            continue;
        };
        let programs = match native_programs(part.data) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{path}: {e}");
                continue;
            }
        };
        println!("; {path}: {} native program(s)", programs.len());
        for (n, program) in programs.iter().enumerate() {
            println!(
                "; program {n}: stage {:?}, wave{}, {} VGPRs, {} bytes of code",
                program.stage,
                if program.wave64 { 64 } else { 32 },
                program.vgprs,
                program.code.len(),
            );
            match gfx10::decode(&program.code) {
                Ok(instructions) => {
                    for i in &instructions {
                        println!("{:6x}  {}", i.offset, i.text(program.wave64));
                    }
                }
                Err(e) => println!("; does not decode: {e}"),
            }
        }
    }
}
