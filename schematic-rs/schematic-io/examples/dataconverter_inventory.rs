//! Dump the constructed registry without duplicating its list of supported types.
//! See scripts/schematic-io/data-converter-coverage.mjs for the source omission gate.
use schematic_io::dataconverter::registry::{ConversionType, registry};

fn main() {
    let registry = registry();
    print!("{{\"schema\":1,\"types\":[");
    for (index, ty) in ConversionType::ALL.iter().enumerate() {
        if index != 0 {
            print!(",");
        }
        let name = ty.name();
        let registrations = if let Some(ty) = registry.data_type(name) {
            ty.registration_inventory()
        } else {
            registry
                .value_type(name)
                .expect("registered type")
                .registration_inventory()
        };
        print!("{{\"name\":");
        let mut encoded_name = String::new();
        schematic_io::json::write_string(name, &mut encoded_name);
        print!("{encoded_name},\"registrations\":[");
        for (index, (version, step, kind, count)) in registrations.iter().enumerate() {
            if index != 0 {
                print!(",");
            }
            print!(
                "{{\"version\":{version},\"step\":{step},\"kind\":\"{kind}\",\"count\":{count}}}"
            );
        }
        print!("]}}");
    }
    println!("]}}");
}
