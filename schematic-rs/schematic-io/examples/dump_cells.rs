//! `cargo run -p schematic-io --release --example dump_cells -- <file>`: import a schematic and print its blocks as
//! text, for the coverage witness of `verification_v2` (`PLAN.md`, 10.13, W1), which reads it.
//!
//! ```
//! S <index> <name> <key>=<value>,...      one line a palette state (index 0 is air and is not printed)
//! C <x> <y> <z> <index>                   one line a block that is not air
//! ```

use schematic_io::image::SECTION_VOLUME;

fn main() {
    let path = std::env::args().nth(1).expect("usage: dump_cells <file>");
    let bytes = std::fs::read(&path).expect("read");
    let image = schematic_io::import(&bytes).expect("import");
    let mut out = String::new();
    for (i, s) in image.states.iter().enumerate().skip(1) {
        let props: Vec<String> = s.properties.iter().map(|(k, v)| format!("{k}={v}")).collect();
        out.push_str(&format!("S {i} {} {}\n", s.name, props.join(",")));
    }
    for sec in &image.sections {
        for li in 0..SECTION_VOLUME {
            let st = sec.state(li);
            if st == 0 {
                continue;
            }
            let x = sec.key[0] * 16 + (li & 15) as i32;
            let z = sec.key[2] * 16 + ((li >> 4) & 15) as i32;
            let y = sec.key[1] * 16 + (li >> 8) as i32;
            out.push_str(&format!("C {x} {y} {z} {st}\n"));
        }
    }
    print!("{out}");
}
