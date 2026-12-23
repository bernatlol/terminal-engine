//! Developer tool: runs a script with the virtual machine, without the rest of the engine.
//!
//! `cargo run -p tern-lang --example run -- FILE.tern [--gc-stress]`

use std::io::Write;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let stress = args.iter().any(|a| a == "--gc-stress");
    args.retain(|a| a != "--gc-stress");
    let [path] = &args[..] else {
        eprintln!("usage: run FILE.tern [--gc-stress]");
        std::process::exit(2);
    };
    let source = std::fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("cannot read {path}: {e}");
        std::process::exit(2);
    });
    let worker = std::thread::Builder::new()
        .stack_size(tern_lang::SCRIPT_STACK_SIZE)
        .spawn({
            let (path, source) = (path.clone(), source);
            move || {
                let module = match tern_lang::parse(&source, &path) {
                    Ok(module) => module,
                    Err(errors) => {
                        eprint!("{}", errors[0].render(&source));
                        return 1;
                    }
                };
                let program = match tern_lang::compile(&module) {
                    Ok(program) => program,
                    Err(error) => {
                        eprint!("{}", error.render(&source));
                        return 1;
                    }
                };
                let out: Box<dyn Write> = Box::new(std::io::BufWriter::new(std::io::stdout()));
                let mut vm = tern_lang::Vm::new(out);
                vm.set_gc_stress(stress);
                match vm.run(&program, &path, &source) {
                    Ok(()) => 0,
                    Err(e) => {
                        let _ = vm.flush();
                        eprintln!("{e}");
                        1
                    }
                }
            }
        })
        .expect("a thread");
    std::process::exit(worker.join().expect("the script thread"));
}
