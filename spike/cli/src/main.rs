fn main() {
    let line = spike_core::describe();
    println!("overseer-spike {line}");
    if !line.contains("envelope=true") || !line.contains("tls=true") {
        std::process::exit(1);
    }
}
