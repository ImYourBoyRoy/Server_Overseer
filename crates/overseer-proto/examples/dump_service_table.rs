//! Prints the snapshot of the service manager's capability and wording tables, for the app to import.
//! `scripts/gen-service-table.sh` writes it to `app/src/lib/generated/service-table.json`.

fn main() {
    let text = serde_json::to_string_pretty(&overseer_proto::services::snapshot()).expect("the snapshot serialises");
    println!("{text}");
}
