use std::path::{Path, PathBuf};
use std::process::ExitCode;

use hf_events::diagnostic::Diagnostics;
use hf_events::{build_pack_with_dialogs, check_pack, vanilla_keys};

const USAGE: &str = "\
hf-events — Highfleet-Events narrative pack compiler (Steam 1.163)

Usage:
  hf-events new <pack-dir> [--id <pack_id>] [--name <display name>] [--lang en|ru|en,ru]
  hf-events check <pack-dir> [--vanilla <english.seria_enc>]
  hf-events build <pack-dir> [--out <dir>] [--vanilla <english.seria_enc>] [--dialogs <Data/Dialogs>]
  hf-events stage <pack-dir> --dialogs <Data/Dialogs>
  hf-events decode <table.seria_enc> <language> [--out <file.tsv>]
  hf-events keys <table.seria_enc> <language>
  hf-events inspect <build-dir>
  hf-events preview <vanilla-dialog-dir> <en|ru> <pack-dir> [<pack-dir> ...]
  hf-events preflight <game-dir>

Commands:
  new      scaffold a new source pack directory (pack.toml, events/*.hfd, loc/<lang>.toml)
  check    parse and compile a pack, reporting diagnostics without writing files
  build    compile a pack into dialogs/<lang>.seria_enc, dialogs/<lang>.tsv, events.json
  stage    run the game's own staging path and print the rows the runtime will register
  decode   decrypt a table and print or write it as TSV
  keys     list the dialogue keys in a table, one per line
  inspect  check that a build directory can be staged by the runtime
  preview  validate the combined vanilla patches in EN/RU and print changed rows
  preflight  validate built Tarkhan packs and their flagship files in a game layout

Options:
  --out <dir>        build output directory (default: <pack-dir>/build)
  --vanilla <file>   reject entries whose key already exists in this vanilla table
  --dialogs <dir>    stock Data/Dialogs directory; required for `stage` and for a pack's vanilla patches
  --id <id>          pack id for `new` (default: directory name; ASCII letters, digits, `_`, `-`)
  --name <name>      display name for `new` (default: pack id)
  --lang <list>      comma-separated languages for `new` (default: `en`; `en,ru` for bilingual)
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    match args[0].as_str() {
        "new" => run_new(&args[1..]),
        "check" => run_check(&args[1..]),
        "build" => run_build(&args[1..]),
        "stage" => run_stage(&args[1..]),
        "decode" => run_decode(&args[1..]),
        "keys" => run_keys(&args[1..]),
        "preview" => match preview_patches(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        "preflight" if args.len() == 2 => {
            match hf_events::tarkhan_preflight::candidates(Path::new(&args[1])) {
                Ok(candidates) => {
                    for candidate in &candidates {
                        println!(
                            "{}: {} / {} / {}",
                            candidate.pack, candidate.id, candidate.flagship, candidate.greeting
                        );
                    }
                    println!(
                        "{} Tarkhan candidate(s); no game files changed",
                        candidates.len()
                    );
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        "inspect" if args.len() == 2 => match hf_events::overlay::load_overlay(Path::new(&args[1]))
        {
            Ok(overlay) => {
                for (language, records) in &overlay.records {
                    println!(
                        "{}: {language}: {} dialogue records",
                        overlay.pack,
                        records.len()
                    );
                }
                for (language, records) in &overlay.patched {
                    println!(
                        "{}: {language}: {} patched vanilla records",
                        overlay.pack,
                        records.len()
                    );
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{}: {error}", args[1]);
                ExitCode::FAILURE
            }
        },
        other => {
            eprintln!("unknown command `{other}`\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn preview_patches(args: &[String]) -> Result<(), String> {
    let [dialogs, language, roots @ ..] = args else {
        return Err("preview needs a vanilla dialogue directory, language and pack".into());
    };
    let index = match language.as_str() {
        "en" => 0,
        "ru" => 1,
        _ => return Err("preview language must be en or ru".into()),
    };
    if roots.is_empty() {
        return Err("preview needs at least one pack directory".into());
    }
    let mut packs = Vec::new();
    for root in roots {
        let mut diagnostics = Diagnostics::new();
        let compiled = check_pack(Path::new(root), &mut diagnostics);
        report_diagnostics(&diagnostics);
        packs.push(compiled.ok_or_else(|| format!("could not compile {root}"))?);
    }
    let read = |filename: &str, lang: &str| {
        let path = Path::new(dialogs).join(filename);
        let bytes = std::fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        hf_events::seria_enc::decode_table(lang, &bytes)
            .ok_or_else(|| format!("unsupported language {lang}"))?
            .map_err(|err| format!("{}: {err}", path.display()))
    };
    packs.sort_by(|a, b| a.pack_id.cmp(&b.pack_id));
    let english = read("english.seria_enc", "en")?;
    let russian = read("russian.seria_enc", "ru")?;
    let composed = hf_events::vanilla_patch::compose_checked(&packs, &english, &russian)?;
    let language_keys = if index == 0 {
        &composed.en_keys
    } else {
        &composed.ru_keys
    };
    for (key, values) in &composed.rows {
        if language_keys.contains(key) {
            println!("#{key}\t{}", values[index]);
        }
    }
    Ok(())
}

fn run_new(args: &[String]) -> ExitCode {
    match scaffold_pack(args) {
        Ok(message) => {
            print!("{message}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn scaffold_pack(args: &[String]) -> Result<String, String> {
    let mut positional = Vec::new();
    let mut id_arg: Option<String> = None;
    let mut name_arg: Option<String> = None;
    let mut langs_arg: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--id" => {
                let value = args.get(index + 1).ok_or("`--id` needs a pack id")?;
                id_arg = Some(value.clone());
                index += 2;
            }
            "--name" => {
                let value = args.get(index + 1).ok_or("`--name` needs a display name")?;
                name_arg = Some(value.clone());
                index += 2;
            }
            "--lang" => {
                let value = args
                    .get(index + 1)
                    .ok_or("`--lang` needs a language list")?;
                langs_arg = Some(value.clone());
                index += 2;
            }
            other if other.starts_with('-') => return Err(format!("unknown option `{other}`")),
            other => {
                positional.push(other.to_string());
                index += 1;
            }
        }
    }
    let Some(dir_arg) = positional.first() else {
        return Err("`new` needs a pack directory".to_string());
    };
    if positional.len() > 1 {
        return Err("`new` takes exactly one pack directory".to_string());
    }

    let root = PathBuf::from(dir_arg);
    let default_id = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_string();
    let id = id_arg.unwrap_or(default_id);
    if id.is_empty()
        || id == "."
        || id == ".."
        || !id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(format!(
            "invalid pack id `{id}`: use ASCII letters, digits, `_` and `-` (and set `--id` explicitly if the directory name differs)"
        ));
    }
    let display_name = name_arg.unwrap_or_else(|| id.clone());

    let mut languages = Vec::new();
    for item in langs_arg
        .as_deref()
        .unwrap_or("en")
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        if !matches!(item, "en" | "ru") {
            return Err(format!(
                "unsupported language `{item}` in `--lang` (use `en` and/or `ru`)"
            ));
        }
        if !languages.iter().any(|lang| lang == item) {
            languages.push(item.to_string());
        }
    }
    if languages.is_empty() {
        languages.push("en".to_string());
    }

    if root.exists() {
        let entries = std::fs::read_dir(&root)
            .map_err(|err| format!("cannot read {}: {err}", root.display()))?;
        if entries.into_iter().next().is_some() {
            return Err(format!(
                "directory {} already exists and is not empty; refusing to overwrite existing files",
                root.display()
            ));
        }
    }
    std::fs::create_dir_all(root.join("events"))
        .and_then(|_| std::fs::create_dir_all(root.join("loc")))
        .map_err(|err| {
            format!(
                "cannot create pack directories in {}: {err}",
                root.display()
            )
        })?;

    let mut namespace: String = id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if !namespace
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        namespace.insert(0, 'n');
    }

    let toml_str = |value: &str| toml::Value::String(value.to_string()).to_string();
    let lang_array = format!(
        "[{}]",
        languages
            .iter()
            .map(|lang| toml_str(lang))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let manifest = format!(
        "id = {id_str}\nname = {name}\nversion = \"0.1.0\"\ndescription = \"Highfleet-Events narrative pack\"\nauthors = []\nlanguages = {langs}\n# load_after = [\"other_pack_id\"]\n",
        id_str = toml_str(&id),
        name = toml_str(&display_name),
        langs = lang_array
    );
    std::fs::write(root.join("pack.toml"), manifest)
        .map_err(|err| format!("cannot write pack.toml: {err}"))?;

    let event_source = format!(
        "// Generated by `hf-events new`. Edit in place under Modloader/events/ and restart\n\
         // HighFleet, or press F9 on the campaign map with `test_event = \"{namespace}.briefing\"`\n\
         // in Modloader/config/hf_events.toml to recompile this pack's source and open `briefing`.\n\
         \n\
         namespace {namespace}\n\
         \n\
         // Automatically rolled on city arrival by relative `weight:` among `city_arrival` events\n\
         // (set `weight: 0` to keep it out of the automatic pool). `max_fires` and `cooldown_days`\n\
         // are NOT enforced by the current runtime and warn when present.\n\
         event harbor_contact {{\n\
         \x20   on: city_arrival\n\
         \x20   weight: 10\n\
         \n\
         \x20   narrate {{\n\
         \x20       $harbor.opening\n\
         \x20   }}\n\
         \n\
         \x20   choice $harbor.opt_trade {{\n\
         \x20       when trait.wealth >= 1\n\
         \x20       roll 70% -> @traded else -> @trade_failed\n\
         \x20   }}\n\
         \n\
         \x20   choice $harbor.opt_listen {{\n\
         \x20       -> @listen\n\
         \x20   }}\n\
         \n\
         \x20   choice $harbor.opt_leave {{\n\
         \x20       -> stop\n\
         \x20   }}\n\
         \n\
         \x20   @traded {{\n\
         \x20       narrate {{ $harbor.traded }}\n\
         \x20       do: {{ gold += 200 }}\n\
         \x20       -> stop\n\
         \x20   }}\n\
         \n\
         \x20   @trade_failed {{\n\
         \x20       narrate {{ $harbor.trade_failed }}\n\
         \x20       -> @listen\n\
         \x20   }}\n\
         \n\
         \x20   @listen {{\n\
         \x20       narrate {{ $harbor.listened }}\n\
         \x20       -> stop\n\
         \x20   }}\n\
         }}\n\
         \n\
         // Opened manually: from another answer, `show_event`, or the dev `test_event` hotkey.\n\
         event briefing {{\n\
         \x20   on: scripted_only\n\
         \n\
         \x20   say PETR left [shadow] {{\n\
         \x20       $briefing.line\n\
         \x20   }}\n\
         \n\
         \x20   choice $briefing.ok -> stop\n\
         }}\n"
    );
    std::fs::write(root.join("events").join("main.hfd"), event_source)
        .map_err(|err| format!("cannot write events/main.hfd: {err}"))?;

    for lang in &languages {
        let loc = if lang == "ru" {
            "[harbor]\n\
             opening = \"Попутчик на пристани предлагает сделку.\"\n\
             opt_trade = \"Рискнуть (нужно состояние не ниже 1)\"\n\
             opt_listen = \"Выслушать слухи\"\n\
             opt_leave = \"Отказаться\"\n\
             traded = \"Сделка удалась: флот получает 200 единиц золота.\"\n\
             trade_failed = \"Сделка сорвалась, но слухи всё ещё можно выслушать.\"\n\
             listened = \"Вы запоминаете услышанное и возвращаетесь к кораблям.\"\n\
             \n\
             [briefing]\n\
             line = \"Служба наблюдения на связи. Корабли ждут вашего приказа.\"\n\
             ok = \"Понятно\"\n"
        } else {
            "[harbor]\n\
             opening = \"A traveller at the docks offers you a deal.\"\n\
             opt_trade = \"Take the risk (requires wealth 1+)\"\n\
             opt_listen = \"Hear the rumors\"\n\
             opt_leave = \"Walk away\"\n\
             traded = \"The deal pays off: your fleet receives 200 gold.\"\n\
             trade_failed = \"The deal falls through, but you can still ask around.\"\n\
             listened = \"You note what you heard and return to your ships.\"\n\
             \n\
             [briefing]\n\
             line = \"Lookout service on the line. Your ships await orders.\"\n\
             ok = \"Understood\"\n"
        };
        std::fs::write(root.join("loc").join(format!("{lang}.toml")), loc)
            .map_err(|err| format!("cannot write loc/{lang}.toml: {err}"))?;
    }

    Ok(format!(
        "scaffolded pack `{id}` at {}\n\
         \n\
         Next steps:\n\
         1. Check it on the host:\n\
         \x20   hf-events check {} --vanilla <game>/Data/Dialogs/english.seria_enc\n\
         2. Copy {} into <game>/Modloader/events/ (keep pack.toml at its root).\n\
         3. In <game>/Modloader/config/hf_events.toml set:\n\
         \x20   enabled = true\n\
         \x20   test_event = \"{namespace}.briefing\"\n\
         \x20   # optional: test_hotkey_vk = 120   # default F9 (Win32 VK code; 0 disables)\n\
         4. Launch HighFleet yourself, open the strategic map with no dialogue open, and press\n\
         \x20   F9: the runtime recompiles {namespace}'s source pack and opens `{namespace}.briefing`\n\
         \x20   without restarting the game. City-arrival packs also auto-roll `on: city_arrival`.\n",
        root.display(),
        root.display(),
        root.display(),
    ))
}

struct Options {
    positional: Vec<String>,
    out: Option<PathBuf>,
    vanilla: Option<PathBuf>,
    dialogs: Option<PathBuf>,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        positional: Vec::new(),
        out: None,
        vanilla: None,
        dialogs: None,
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--out" => {
                let Some(value) = args.get(index + 1) else {
                    return Err("`--out` needs a directory".to_string());
                };
                options.out = Some(PathBuf::from(value));
                index += 2;
            }
            "--vanilla" => {
                let Some(value) = args.get(index + 1) else {
                    return Err("`--vanilla` needs a table path".to_string());
                };
                options.vanilla = Some(PathBuf::from(value));
                index += 2;
            }
            "--dialogs" => {
                let Some(value) = args.get(index + 1) else {
                    return Err("`--dialogs` needs a directory".to_string());
                };
                options.dialogs = Some(PathBuf::from(value));
                index += 2;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option `{other}`"));
            }
            other => {
                options.positional.push(other.to_string());
                index += 1;
            }
        }
    }
    Ok(options)
}

fn run_check(args: &[String]) -> ExitCode {
    let options = match parse_options(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let Some(pack_dir) = options.positional.first() else {
        eprintln!("`check` needs a pack directory\n\n{USAGE}");
        return ExitCode::FAILURE;
    };
    let pack_dir = PathBuf::from(pack_dir);

    let mut diagnostics = Diagnostics::new();
    let compiled = check_pack(&pack_dir, &mut diagnostics);
    if let Some(compiled) = &compiled {
        if let Some(vanilla) = &options.vanilla {
            check_collisions(compiled, vanilla, &mut diagnostics);
        }
    }
    report_diagnostics(&diagnostics);

    match compiled {
        Some(compiled) if !diagnostics.has_errors() => {
            let nodes: usize = compiled.events.iter().map(|event| event.node_count).sum();
            println!(
                "pack `{}`: {} event(s), {} dialogue node(s), {} language(s)",
                compiled.pack_id,
                compiled.events.len(),
                nodes,
                compiled.entries_by_language.len()
            );
            ExitCode::SUCCESS
        }
        _ => ExitCode::FAILURE,
    }
}

fn run_build(args: &[String]) -> ExitCode {
    let options = match parse_options(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let Some(pack_dir) = options.positional.first() else {
        eprintln!("`build` needs a pack directory\n\n{USAGE}");
        return ExitCode::FAILURE;
    };
    let pack_dir = PathBuf::from(pack_dir);
    let output_dir = options
        .out
        .clone()
        .unwrap_or_else(|| pack_dir.join("build"));

    let mut diagnostics = Diagnostics::new();
    let report = build_pack_with_dialogs(
        &pack_dir,
        &output_dir,
        options.dialogs.as_deref(),
        &mut diagnostics,
    );

    if let Some(vanilla) = &options.vanilla {
        if let Some(compiled) = check_pack(&pack_dir, &mut diagnostics) {
            check_collisions(&compiled, vanilla, &mut diagnostics);
        }
    }

    report_diagnostics(&diagnostics);

    match report {
        Some(report) if !diagnostics.has_errors() => {
            println!(
                "built pack `{}`: {} event(s), {} dialogue node(s) -> {}",
                report.pack_id,
                report.event_count,
                report.node_count,
                report.output_dir.display()
            );
            for (language, count) in &report.entry_counts {
                println!(
                    "  {language}: {count} dialogue entr{}",
                    if *count == 1 { "y" } else { "ies" }
                );
            }
            for (language, count) in &report.patched_counts {
                println!(
                    "  {language}: {count} patched vanilla entr{}",
                    if *count == 1 { "y" } else { "ies" }
                );
            }
            ExitCode::SUCCESS
        }
        _ => ExitCode::FAILURE,
    }
}

/// Runs the runtime's own staging path and prints the records the game will register.
fn run_stage(args: &[String]) -> ExitCode {
    let options = match parse_options(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let Some(pack_dir) = options.positional.first() else {
        eprintln!("`stage` needs a pack directory\n\n{USAGE}");
        return ExitCode::FAILURE;
    };
    let Some(dialogs) = options.dialogs.as_deref() else {
        eprintln!("`stage` needs `--dialogs <game>/Data/Dialogs`\n\n{USAGE}");
        return ExitCode::FAILURE;
    };
    match hf_events::staging::stage_pack(Path::new(pack_dir), dialogs) {
        Ok(staged) => {
            println!("pack `{}`", staged.pack_id);
            for (language, records) in &staged.rows {
                println!("{language}: {} record(s)", records.len());
                let Some(encoding) = hf_events::seria_enc::code_page(language) else {
                    continue;
                };
                for record in records {
                    let (text, _, _) = encoding.decode(record);
                    println!("  {text}");
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run_decode(args: &[String]) -> ExitCode {
    let options = match parse_options(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let Some(table_path) = options.positional.first() else {
        eprintln!("`decode` needs a table path and a language\n\n{USAGE}");
        return ExitCode::FAILURE;
    };
    let Some(language) = options.positional.get(1) else {
        eprintln!("`decode` needs a language (`en` or `ru`)\n\n{USAGE}");
        return ExitCode::FAILURE;
    };

    let bytes = match std::fs::read(table_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("cannot read {table_path}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let table = match hf_events::seria_enc::decode_table(language, &bytes) {
        Some(Ok(table)) => table,
        Some(Err(error)) => {
            eprintln!("{table_path}: {error}");
            return ExitCode::FAILURE;
        }
        None => {
            eprintln!("no code page is defined for language `{language}`");
            return ExitCode::FAILURE;
        }
    };

    let mut output = String::new();
    for (key, value) in &table {
        output.push('#');
        output.push_str(key);
        output.push('\t');
        output.push_str(value);
        output.push('\n');
    }

    match options.out {
        Some(path) => match std::fs::write(&path, output) {
            Ok(()) => {
                println!("wrote {} entries to {}", table.len(), path.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("cannot write {}: {error}", path.display());
                ExitCode::FAILURE
            }
        },
        None => {
            print!("{output}");
            ExitCode::SUCCESS
        }
    }
}

fn run_keys(args: &[String]) -> ExitCode {
    let options = match parse_options(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let Some(table_path) = options.positional.first() else {
        eprintln!("`keys` needs a table path and a language\n\n{USAGE}");
        return ExitCode::FAILURE;
    };
    let Some(language) = options.positional.get(1) else {
        eprintln!("`keys` needs a language (`en` or `ru`)\n\n{USAGE}");
        return ExitCode::FAILURE;
    };

    match vanilla_keys(&PathBuf::from(table_path), language) {
        Ok(keys) => {
            for key in keys {
                println!("{key}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn check_collisions(
    compiled: &hf_events::compiler::CompiledPack,
    vanilla: &Path,
    diagnostics: &mut Diagnostics,
) {
    let language =
        if vanilla.file_name().and_then(|name| name.to_str()) == Some("russian.seria_enc") {
            "ru"
        } else {
            "en"
        };
    let keys = match vanilla_keys(vanilla, language) {
        Ok(keys) => keys,
        Err(error) => {
            diagnostics.error_plain("vanilla-read", error);
            return;
        }
    };
    let pack_keys: std::collections::BTreeSet<&str> = compiled
        .entries_by_language
        .values()
        .flatten()
        .map(|entry| entry.key.as_str())
        .collect();
    for key in pack_keys {
        if keys.contains(key) {
            diagnostics.error_plain(
                "key-collision",
                format!(
                    "pack key `{}` already exists in {}; choose another namespace",
                    key,
                    vanilla.display()
                ),
            );
        }
    }
}

fn report_diagnostics(diagnostics: &Diagnostics) {
    for diagnostic in diagnostics.iter() {
        eprintln!("{}", diagnostic.render());
    }
    if !diagnostics.is_empty() {
        eprintln!(
            "{} error(s), {} warning(s)",
            diagnostics.error_count(),
            diagnostics.warning_count()
        );
    }
}
