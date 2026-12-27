//! pokoin-tcgcsv-archive: the command line, one run, one exit code. See
//! `tcgcsv_archive`.

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let command = match tcgcsv_archive::parse(argv) {
        Ok(command) => command,
        Err(error) => {
            // A refused command line is the usage, and the usage is not a run.
            eprintln!("{}: {error}", tcgcsv_archive::NAME);
            std::process::exit(2);
        }
    };
    let code = match tcgcsv_archive::dispatch(command) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{}: {error}", tcgcsv_archive::NAME);
            1
        }
    };
    std::process::exit(code);
}
