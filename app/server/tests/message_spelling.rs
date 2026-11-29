// Rust permits a backslash followed by a newline and whitespace inside a
// string literal; those characters do not appear in the resulting message.
fn join_literal_lines(text: &str) -> String {
    regex::Regex::new(r"\\\r?\n\s*")
        .unwrap()
        .replace_all(text, "")
        .into_owned()
}

#[test]
fn spelling_scan_joins_continued_literal_lines() {
    let literal = "job was can\\
    celled";
    assert!(join_literal_lines(literal).contains("cancelled"));
}

// The public message sources that have been audited for American spelling.
// These files also contain protocol values, which must keep their shipped bytes.
#[test]
fn engine_messages_use_american_spelling() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fn collect_sources(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().unwrap() != "tests" {
                    collect_sources(&path, files);
                }
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && path.file_name().unwrap() != "tests.rs"
                && !path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with("_tests.rs")
            {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    for component in [
        "core",
        "media",
        "native-runtime-context",
        "perception",
        "export",
        "server",
        "recorder/record-core",
        "recorder/record-capture",
        "recorder/record-engine",
        "recorder/record-render",
        "recorder/record-recovery",
    ] {
        let dir = root.join("app").join(component).join("src");
        if dir.exists() {
            collect_sources(&dir, &mut files);
        }
    }
    let literals = regex::Regex::new(r#"(?s)"([^"\\]*(?:\\.[^"\\]*)*)""#).unwrap();
    let british = regex::Regex::new(r"(?i)\b(cancelled|cancelling|labelled|labelling|relabelled|colours?|coloured|colourful|colouring|behaviours?|centres?|centred|grey(?:s|ed|ing)?|organis(?:e[ds]?|ing|ations?)|favourites?|analys(?:e[ds]?|ing)|finalis(?:e[ds]?|ing)|initialis(?:e[ds]?|ing|ations?)|licenc(?:e|es)|neighbours?|favour(?:s|ed|ing)?|honour(?:s|ed|ing)?|catalogue[ds]?|cataloguing|recognis(?:e[ds]?|ing|ations?)|serialis(?:e[ds]?|ing|ations?)|normalis(?:e[ds]?|ing|ations?)|synchronis(?:e[ds]?|ing|ations?)|modell(?:ed|ing)|travell(?:ed|ing|er|ers)|fulfil(?:s|led|ling|ment)?|programmes?|whilst|amongst)\b").unwrap();
    // Exact protocol values and externally supplied text matched by the chat parser.
    let allowed = [
        "cancelled",
        "cancelled mcp tool call",
        "user cancelled mcp",
        // Internal test diagnostic, not a message returned by the engine.
        "flat grey has no spread/chroma",
        // Serialized overlay field and accepted positioning alias.
        "colour",
        // External encoder output is parsed verbatim.
        "failed to initialise",
        "centre",
        // FFmpeg filter graph labels are identifiers, not prose.
        "[{tag}_{colour}][{tag}_masked_a]alphamerge=shortest=1,format={yuva}",
        "set shape to circle or rounded, ring.width above 0 and at most 0.25, and ring.colour (the field keeps this spelling) to #RRGGBB or #RRGGBBAA in edit.transform",
    ];
    let mut failures = Vec::new();
    for file in files {
        let contents = std::fs::read_to_string(&file).unwrap();
        // Preserve newlines for accurate line numbers while excluding comments and
        // the inline test section, as in the original source scan.
        let mut source = String::new();
        for line in contents.lines() {
            if line.trim_start().starts_with("#[cfg(test)]") {
                break;
            }
            if !line.trim_start().starts_with("//") {
                source.push_str(line);
            }
            source.push('\n');
        }
        for literal in literals.captures_iter(&source) {
            let text = &literal[1];
            let joined = join_literal_lines(text);
            if british.is_match(&joined) && !allowed.contains(&joined.as_str()) {
                let line = source[..literal.get(0).unwrap().start()]
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count()
                    + 1;
                failures.push(format!("{}:{}: {}", file.display(), line, text));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "British spelling in message sources:\n{}",
        failures.join("\n")
    );
}
