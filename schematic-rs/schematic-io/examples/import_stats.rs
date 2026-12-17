//! `cargo run -p schematic-io --release --example import_stats -- <files...>`: import each file and print what came
//! out and how long it took (a native measure of the decode path).

fn main() {
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("read");
        let start = std::time::Instant::now();
        match schematic_io::import(&bytes) {
            Ok(image) => {
                let elapsed = start.elapsed();
                println!(
                    "{path}: {} blocks, {} states, {} sections, {} block entities, {} entities, size {:?}, losses {} | import {:.1} ms",
                    image.block_count,
                    image.states.len(),
                    image.sections.len(),
                    image.block_entities.len(),
                    image.entities.len(),
                    image.size,
                    image.losses.len(),
                    elapsed.as_secs_f64() * 1e3,
                );
            }
            Err(e) => println!("{path}: ERROR {e}"),
        }
    }
}
