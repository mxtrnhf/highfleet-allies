use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use encoding_rs::{Encoding, WINDOWS_1251, WINDOWS_1252};

use crate::ast::{
    CheckedTrait, DiceRoll, Effect, EventDef, FileAst, Item, PresentationAttrs, Side, Target,
    TextRef, TraitCheck,
};
use crate::diagnostic::Diagnostics;
use crate::loc::Locale;
use crate::pack::Pack;
use crate::parser::parse_file;

/// The dialogue panel has three answer rows; the vanilla tables never exceed three `<ANS=...>`
/// entries on one dialogue node.
pub(crate) const MAX_CHOICES: usize = 3;

const VANILLA_NPCS: &[&str] = &[
    "PETR", "DAUD", "FASIL", "BOY", "HIRE", "OMAR", "GOVERNOR", "AIRBORNE", "LOCAL", "HISSID",
    "HARISHID", "GIRL", "SCOUT", "VETERAN", "KNIGHT", "PROPHET",
];

const VANILLA_LOYALTY_NPCS: &[&str] = &[
    "GIRL", "HARISHID", "HISSID", "KNIGHT", "SCOUT", "AIRBORNE", "VETERAN", "OMAR", "PETR", "DAUD",
    "FASIL", "PROPHET", "GOVERNOR", "BOY",
];

#[derive(Debug, Clone)]
pub struct CompiledEntry {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct CompiledEventMeta {
    pub pack_id: String,
    pub namespace: String,
    pub name: String,
    pub base_key: String,
    pub root_key: String,
    pub trigger: String,
    pub weight: u32,
    pub max_fires: Option<u32>,
    pub cooldown_days: Option<u32>,
    pub node_count: usize,
}

#[derive(Debug)]
pub struct CompiledPack {
    pub pack_id: String,
    pub events: Vec<CompiledEventMeta>,
    pub entries_by_language: BTreeMap<String, Vec<CompiledEntry>>,
    pub vanilla_patches: Vec<crate::vanilla_patch::VanillaPatch>,
    pub tarkhans: Vec<crate::tarkhan::CompiledTarkhan>,
}

struct NodeDraft {
    key: String,
    line: usize,
    kind: NodeKind,
    choices: Vec<ChoiceDraft>,
    effects: Vec<Effect>,
    terminator: Terminator,
}

enum NodeKind {
    Card {
        title: TextRef,
        image: String,
        music: Option<String>,
        sound: Option<String>,
        body: TextRef,
    },
    Say {
        speaker: Option<String>,
        side: Option<Side>,
        attrs: PresentationAttrs,
        body: TextRef,
    },
}

struct ChoiceDraft {
    line: usize,
    label: TextRef,
    precheck: Option<TraitCheck>,
    check: Option<CheckedTrait>,
    dice: Option<DiceRoll>,
    effects: Vec<Effect>,
    target: Target,
}

enum Terminator {
    ImplicitFallthrough,
    Explicit(Target),
}

struct FailRelay {
    fail_key: String,
    target_label: String,
}

pub fn compile_pack(pack: &Pack, diagnostics: &mut Diagnostics) -> Option<CompiledPack> {
    let tarkhan_path = pack.root.join("tarkhans.toml");
    let tarkhan_definitions = match crate::tarkhan::read(pack) {
        Ok(definitions) => definitions,
        Err(error) => {
            diagnostics.error("tarkhan", tarkhan_path.as_path(), None, error);
            return None;
        }
    };
    let mut parsed_files = Vec::new();
    for source_path in &pack.event_sources {
        match std::fs::read_to_string(source_path) {
            Ok(source) => parsed_files.push(parse_file(source_path, &source, diagnostics)),
            Err(error) => diagnostics.error(
                "event-read",
                source_path,
                None,
                format!("cannot read event file: {error}"),
            ),
        }
    }

    if diagnostics.has_errors() {
        return None;
    }

    let mut used_loc_keys = BTreeSet::new();
    let mut seen_event_roots = BTreeMap::<String, (PathBuf, usize)>::new();
    let mut events_meta = Vec::new();
    let mut entries_by_language: BTreeMap<String, Vec<CompiledEntry>> = pack
        .manifest
        .languages
        .iter()
        .map(|language| (language.clone(), Vec::new()))
        .collect();

    for file in &parsed_files {
        let namespace = file
            .namespace
            .as_deref()
            .unwrap_or(pack.manifest.id.as_str());
        for event in &file.events {
            compile_event(
                pack,
                file,
                namespace,
                event,
                &tarkhan_definitions,
                &mut seen_event_roots,
                &mut used_loc_keys,
                &mut events_meta,
                &mut entries_by_language,
                diagnostics,
            );
        }
    }

    let vanilla_patches = match crate::vanilla_patch::compile_patches(
        pack,
        &events_meta,
        &mut used_loc_keys,
        diagnostics,
    ) {
        Ok(patches) => patches,
        Err(error) => {
            diagnostics.error(
                "vanilla-patch",
                pack.root.join("vanilla-patches.toml"),
                None,
                error,
            );
            return None;
        }
    };

    let tarkhans = match tarkhan_definitions.compile(
        pack,
        &events_meta,
        &mut entries_by_language,
        &mut used_loc_keys,
        diagnostics,
    ) {
        Ok(tarkhans) => tarkhans,
        Err(error) => {
            diagnostics.error("tarkhan", tarkhan_path.as_path(), None, error);
            return None;
        }
    };

    for (language, locale) in &pack.locales {
        let loc_path = pack.root.join("loc").join(format!("{language}.toml"));
        for key in locale.keys() {
            if !used_loc_keys.contains(key) {
                diagnostics.warning(
                    "loc-unused",
                    &loc_path,
                    None,
                    format!("unused localization key `{key}` in `{language}.toml`"),
                );
            }
        }
    }

    if pack.manifest.languages.len() > 1 {
        for file in &parsed_files {
            for event in &file.events {
                warn_inline_text(&file.path, &event.items, diagnostics);
            }
        }
    }

    let primary = pack.primary_language();
    for game_language in ["en", "ru"] {
        if !pack
            .manifest
            .languages
            .iter()
            .any(|lang| lang == game_language)
        {
            diagnostics.warning(
                "loc-language-fallback",
                pack.root.join("pack.toml"),
                None,
                format!(
                    "pack does not declare `{game_language}`; its dialogue keys will fall back to `{primary}` text in `{game_language}` sessions when encodable in that table's code page (Cyrillic `ru` text cannot encode into the `en` table; declare `{game_language}` and translate loc/{game_language}.toml to localize it)"
                ),
            );
        }
    }

    if diagnostics.has_errors() {
        None
    } else {
        Some(CompiledPack {
            pack_id: pack.manifest.id.clone(),
            events: events_meta,
            entries_by_language,
            vanilla_patches,
            tarkhans,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn compile_event(
    pack: &Pack,
    file: &FileAst,
    namespace: &str,
    event: &EventDef,
    tarkhans: &crate::tarkhan::Definitions,
    seen_roots: &mut BTreeMap<String, (PathBuf, usize)>,
    used_loc_keys: &mut BTreeSet<String>,
    events_meta: &mut Vec<CompiledEventMeta>,
    entries_by_language: &mut BTreeMap<String, Vec<CompiledEntry>>,
    diagnostics: &mut Diagnostics,
) {
    let prefix = format!(
        "HFE_{}_{}",
        sanitize_key_part(namespace),
        sanitize_key_part(&event.name)
    );

    if let Some((prev_file, prev_line)) =
        seen_roots.insert(prefix.clone(), (file.path.clone(), event.line))
    {
        diagnostics.error(
            "event-duplicate",
            &file.path,
            Some(event.line),
            format!(
                "duplicate event `{}` in namespace `{namespace}` (previously at {}:{prev_line})",
                event.name,
                prev_file.display()
            ),
        );
        return;
    }

    let trigger = event
        .trigger
        .clone()
        .unwrap_or_else(|| "scripted_only".to_string());
    validate_trigger(&file.path, event.line, &trigger, diagnostics);
    if event.max_fires.is_some() {
        diagnostics.warning(
            "event-attribute-unimplemented",
            &file.path,
            Some(event.line),
            "`max_fires` is recorded in metadata but is NOT enforced by the hf_events runtime (it is not saved in campaigns and does not limit firing). Remove `max_fires` or enforce the limit from your mod; for `on: city_arrival` the event can be drawn on every city landing",
        );
    }
    if event.cooldown_days.is_some() {
        diagnostics.warning(
            "event-attribute-unimplemented",
            &file.path,
            Some(event.line),
            "`cooldown_days` is recorded in metadata but is NOT enforced by the hf_events runtime; do not rely on it to space out city-arrival or scheduled events",
        );
    }

    let mut nodes = Vec::<NodeDraft>::new();
    let mut label_keys = BTreeMap::<String, String>::new();
    let mut next_number = 1usize;

    build_sequence(
        &file.path,
        &prefix,
        &event.items,
        &mut next_number,
        &mut nodes,
        &mut label_keys,
        diagnostics,
    );

    if nodes.is_empty() {
        diagnostics.error(
            "event-empty",
            &file.path,
            Some(event.line),
            format!("event `{}` produces no dialogue nodes", event.name),
        );
        return;
    }

    // Terminal choices lower directly to the native `|EXIT` answer token (as vanilla screens do)
    // instead of a generated `<SCR=STOP>`/`<SCR=EXIT>` relay node, which would be shown as an
    // empty dialogue page before closing.

    // Validate speaker names, loyalty targets, and label targets, and build failure relays.
    // HighFleet derives `<answer_target>_FAIL` from the literal token in `<ANS=...,TARGET,...>`.
    let mut choice_targets: Vec<Vec<String>> = nodes
        .iter()
        .map(|node| {
            node.choices
                .iter()
                .map(|choice| {
                    choice_answer_target_key(&choice.target, &label_keys)
                        .unwrap_or_else(|| "EXIT".to_string())
                })
                .collect()
        })
        .collect();
    let mut relays = Vec::<FailRelay>::new();
    let mut pass_relays = Vec::<(String, String)>::new();
    let mut seen_relays = BTreeMap::<String, String>::new();
    let mut reserved_keys = BTreeSet::<String>::new();
    for node in &nodes {
        reserved_keys.insert(node.key.clone());
    }
    for key in label_keys.values() {
        reserved_keys.insert(key.clone());
    }
    for key in choice_targets.iter().flatten() {
        reserved_keys.insert(fail_key_for(key));
    }
    let mut next_relay = 1usize;

    for (node_index, node) in nodes.iter().enumerate() {
        validate_node(
            &file.path,
            &prefix,
            node,
            &label_keys,
            tarkhans,
            diagnostics,
        );
        for (choice_index, choice) in node.choices.iter().enumerate() {
            validate_effects(&file.path, &choice.effects, diagnostics);
            validate_target(&file.path, &choice.target, &label_keys, diagnostics);

            if choice.check.is_some() && choice.dice.is_some() {
                diagnostics.error(
                    "choice-double-gate",
                    &file.path,
                    Some(choice.line),
                    "a choice cannot combine a trait branch check (`if`/`test:`) and a dice roll (`roll`/`dice:`): both route failures through the same `<target>_FAIL` key",
                );
            }

            // `if`/`roll` (and legacy `test:`/`dice:`) make the game look up `<target>_FAIL` on failure.
            let gate = choice
                .dice
                .as_ref()
                .map(|dice| (dice.on_fail.as_str(), dice.line))
                .or_else(|| {
                    choice
                        .check
                        .as_ref()
                        .map(|check| (check.on_fail.as_str(), check.line))
                });

            let Some((fail_label, fail_line)) = gate else {
                continue;
            };

            if !label_keys.contains_key(fail_label) {
                diagnostics.error(
                    "gate-unknown-label",
                    &file.path,
                    Some(fail_line),
                    format!(
                        "unknown failure label `@{fail_label}` for `else ->` / `on_fail ->` in this event (declare `@label {{ ... }}` inside the same event)"
                    ),
                );
                continue;
            }

            let Some(base_success_key) = choice_targets
                .get(node_index)
                .and_then(|targets| targets.get(choice_index))
                .cloned()
            else {
                continue;
            };

            let mut success_key = base_success_key;
            let mut fail_key = fail_key_for(&success_key);
            if seen_relays
                .get(&fail_key)
                .is_some_and(|existing| existing != fail_label)
            {
                // Another choice jumps to the same success target with a different failure
                // destination: route this choice through a unique 1-node pass-through key so
                // `<pass_key>_FAIL` is unambiguous and its success path still reaches `success_key`.
                let pass_key = loop {
                    let candidate = format!("{prefix}_RELAY_{next_relay}");
                    next_relay += 1;
                    if !reserved_keys.contains(&candidate)
                        && !reserved_keys.contains(&fail_key_for(&candidate))
                    {
                        break candidate;
                    }
                };
                reserved_keys.insert(pass_key.clone());
                reserved_keys.insert(fail_key_for(&pass_key));
                pass_relays.push((pass_key.clone(), success_key));
                if let Some(slot) = choice_targets
                    .get_mut(node_index)
                    .and_then(|targets| targets.get_mut(choice_index))
                {
                    *slot = pass_key.clone();
                }
                success_key = pass_key;
                fail_key = fail_key_for(&success_key);
            }

            if !seen_relays.contains_key(&fail_key) {
                seen_relays.insert(fail_key.clone(), fail_label.to_string());
                relays.push(FailRelay {
                    fail_key,
                    target_label: fail_label.to_string(),
                });
            }
        }
    }

    let root_key = nodes
        .first()
        .map(|node| node.key.clone())
        .unwrap_or_else(|| format!("{prefix}_1"));
    let total_nodes = nodes.len() + relays.len() + pass_relays.len();
    let mut banner_keys = BTreeMap::new();
    collect_banner_loc_keys(&event.items, &mut banner_keys);

    for language in &pack.manifest.languages {
        let locale = pack.locales.get(language);
        let output = entries_by_language.entry(language.clone()).or_default();

        for (loc_key, line) in &banner_keys {
            let key = banner_key(&prefix, loc_key);
            let value = resolve_text(
                pack,
                &file.path,
                language,
                locale,
                used_loc_keys,
                &TextRef::LocKey {
                    key: loc_key.clone(),
                    line: *line,
                },
                diagnostics,
            );
            check_codepage(&file.path, *line, language, &key, &value, diagnostics);
            output.push(CompiledEntry { key, value });
        }

        for (index, node) in nodes.iter().enumerate() {
            let next_key = nodes.get(index + 1).map(|candidate| candidate.key.as_str());
            let choice_target_slice = choice_targets.get(index).map(Vec::as_slice).unwrap_or(&[]);
            let value = render_node(
                pack,
                &file.path,
                &prefix,
                language,
                locale,
                used_loc_keys,
                node,
                next_key,
                &label_keys,
                choice_target_slice,
                diagnostics,
            );
            check_codepage(
                &file.path,
                node.line,
                language,
                &node.key,
                &value,
                diagnostics,
            );
            output.push(CompiledEntry {
                key: node.key.clone(),
                value,
            });
        }

        for relay in &relays {
            if let Some(dest_key) = label_keys.get(&relay.target_label) {
                let value = format!("<SCR=CONTINUE|{dest_key}>");
                output.push(CompiledEntry {
                    key: relay.fail_key.clone(),
                    value,
                });
            }
        }

        for (pass_key, dest_key) in &pass_relays {
            let value = match dest_key.as_str() {
                "EXIT" => "<SCR=EXIT>".to_string(),
                "STOP" => "<SCR=STOP>".to_string(),
                _ => format!("<SCR=CONTINUE|{dest_key}>"),
            };
            output.push(CompiledEntry {
                key: pass_key.clone(),
                value,
            });
        }
    }

    events_meta.push(CompiledEventMeta {
        pack_id: pack.manifest.id.clone(),
        namespace: namespace.to_string(),
        name: event.name.clone(),
        base_key: prefix,
        root_key,
        trigger,
        weight: event.weight.unwrap_or(10),
        max_fires: event.max_fires,
        cooldown_days: event.cooldown_days,
        node_count: total_nodes,
    });
}

fn warn_inline_text(path: &Path, items: &[Item], diagnostics: &mut Diagnostics) {
    for item in items {
        match item {
            Item::Label { items: inner, .. } => warn_inline_text(path, inner, diagnostics),
            Item::Card { title, body, .. } => {
                warn_inline_ref(path, title, diagnostics);
                warn_inline_ref(path, body, diagnostics);
            }
            Item::Say { body, .. } => warn_inline_ref(path, body, diagnostics),
            Item::Choice { label, .. } => warn_inline_ref(path, label, diagnostics),
            Item::Do { .. } | Item::Jump { .. } => {}
        }
    }
}

fn warn_inline_ref(path: &Path, text_ref: &TextRef, diagnostics: &mut Diagnostics) {
    if matches!(text_ref, TextRef::Inline { .. }) {
        diagnostics.warning(
            "inline-text-multilang",
            path,
            Some(text_ref.line()),
            "inline text is language-independent and will appear untranslated in every language; use `$loc.key` for any pack that declares more than one language",
        );
    }
}

fn build_sequence(
    path: &Path,
    prefix: &str,
    items: &[Item],
    next_number: &mut usize,
    nodes: &mut Vec<NodeDraft>,
    label_keys: &mut BTreeMap<String, String>,
    diagnostics: &mut Diagnostics,
) {
    let mut block_start = nodes.len();

    for item in items {
        match item {
            Item::Label {
                name,
                line,
                items: inner,
            } => {
                // Falling through into a label is legal and common in vanilla data: the previous
                // node's `<SCR=CONTINUE>` resolves to the label's first key because keys are
                // allocated in source order.
                let first_key = format!("{prefix}_{}", *next_number);
                if label_keys.insert(name.clone(), first_key).is_some() {
                    diagnostics.error(
                        "label-duplicate",
                        path,
                        Some(*line),
                        format!("duplicate label `@{name}` in the same event"),
                    );
                }

                let sub_start = nodes.len();
                build_sequence(
                    path,
                    prefix,
                    inner,
                    next_number,
                    nodes,
                    label_keys,
                    diagnostics,
                );
                if nodes.len() == sub_start {
                    diagnostics.error(
                        "label-empty",
                        path,
                        Some(*line),
                        format!(
                            "label `@{name}` must contain at least one `card`, `say`, or `narrate`"
                        ),
                    );
                }
                block_start = nodes.len();
            }
            Item::Card {
                line,
                title,
                image,
                music,
                sound,
                body,
            } => {
                ensure_open_node_can_advance(path, *line, &nodes[block_start..], diagnostics);
                let key = alloc_key(prefix, next_number);
                nodes.push(NodeDraft {
                    key,
                    line: *line,
                    kind: NodeKind::Card {
                        title: title.clone(),
                        image: image.clone(),
                        music: music.clone(),
                        sound: sound.clone(),
                        body: body.clone(),
                    },
                    choices: Vec::new(),
                    effects: Vec::new(),
                    terminator: Terminator::ImplicitFallthrough,
                });
            }
            Item::Say {
                line,
                speaker,
                side,
                attrs,
                body,
            } => {
                ensure_open_node_can_advance(path, *line, &nodes[block_start..], diagnostics);
                let key = alloc_key(prefix, next_number);
                nodes.push(NodeDraft {
                    key,
                    line: *line,
                    kind: NodeKind::Say {
                        speaker: speaker.clone(),
                        side: *side,
                        attrs: attrs.clone(),
                        body: body.clone(),
                    },
                    choices: Vec::new(),
                    effects: Vec::new(),
                    terminator: Terminator::ImplicitFallthrough,
                });
            }
            Item::Choice {
                line,
                label,
                precheck,
                check,
                dice,
                effects,
                target,
            } => {
                if nodes.len() == block_start {
                    diagnostics.error(
                        "choice-without-speaker",
                        path,
                        Some(*line),
                        "`choice` attaches to the node directly above it: it must follow a `say`, `narrate`, or `card` inside the same block (and before any `->` jump or closing `}`). Move this `choice` immediately below the `say`/`narrate`/`card` it belongs to",
                    );
                    continue;
                }
                let Some(current) = nodes.last_mut() else {
                    continue;
                };
                if matches!(current.terminator, Terminator::Explicit(_)) {
                    diagnostics.error(
                        "choice-after-jump",
                        path,
                        Some(*line),
                        "cannot attach `choice` after an explicit `->` jump on the same node: the `->` already ended the node so the button would never be reachable. Move `choice` above the node's `->`, or give it its own `say`/`narrate` node inside a `@label` block",
                    );
                }
                current.choices.push(ChoiceDraft {
                    line: *line,
                    label: label.clone(),
                    precheck: precheck.clone(),
                    check: check.clone(),
                    dice: dice.clone(),
                    effects: effects.clone(),
                    target: target.clone(),
                });
            }
            Item::Do { line, effects } => {
                if nodes.len() == block_start {
                    diagnostics.error(
                        "do-without-node",
                        path,
                        Some(*line),
                        "`do:` attaches effects to the node directly above it: place `do:` below a `say`, `narrate`, or `card` node, or inside a `choice { ... }` block",
                    );
                    continue;
                }
                let Some(current) = nodes.last_mut() else {
                    continue;
                };
                current.effects.extend(effects.iter().cloned());
            }
            Item::Jump { line, target } => {
                if nodes.len() == block_start {
                    diagnostics.error(
                        "jump-without-node",
                        path,
                        Some(*line),
                        "`->` jump must follow a `say`, `narrate`, or `card` node (or `choice` target) in the same block; start the block with a node before jumping",
                    );
                    continue;
                }
                let Some(current) = nodes.last_mut() else {
                    continue;
                };
                if !current.choices.is_empty() {
                    diagnostics.error(
                        "jump-with-choices",
                        path,
                        Some(*line),
                        "cannot combine `choice` buttons and a bare `->` jump on the same node",
                    );
                }
                if matches!(current.terminator, Terminator::Explicit(_)) {
                    diagnostics.error(
                        "jump-duplicate",
                        path,
                        Some(*line),
                        "duplicate `->` terminator on the same node",
                    );
                }
                current.terminator = Terminator::Explicit(target.clone());
            }
        }
    }

    if nodes.len() > block_start {
        if let Some(last) = nodes.last() {
            if last.choices.is_empty() && matches!(last.terminator, Terminator::ImplicitFallthrough)
            {
                diagnostics.error(
                    "flow-dangling-end",
                    path,
                    Some(last.line),
                    format!(
                        "final node `{}` in block has no `choice` and no `->` terminator (`-> stop`, `-> exit`, or `-> @label`)",
                        last.key
                    ),
                );
            }
        }
    }
}

fn ensure_open_node_can_advance(
    path: &Path,
    line: usize,
    block_nodes: &[NodeDraft],
    diagnostics: &mut Diagnostics,
) {
    let Some(prev) = block_nodes.last() else {
        return;
    };
    if !prev.choices.is_empty() || matches!(prev.terminator, Terminator::Explicit(_)) {
        diagnostics.error(
            "flow-unreachable",
            path,
            Some(line),
            format!(
                "statement is unreachable after `{}` (which already ended with choices or `->`); start a new `@label` block instead",
                prev.key
            ),
        );
    }
}

fn alloc_key(prefix: &str, next_number: &mut usize) -> String {
    let key = format!("{prefix}_{}", *next_number);
    *next_number += 1;
    key
}

fn validate_node(
    path: &Path,
    prefix: &str,
    node: &NodeDraft,
    label_keys: &BTreeMap<String, String>,
    tarkhans: &crate::tarkhan::Definitions,
    diagnostics: &mut Diagnostics,
) {
    if let NodeKind::Say {
        speaker: Some(npc), ..
    } = &node.kind
    {
        if !VANILLA_NPCS.contains(&npc.as_str()) && !tarkhans.has_speaker(npc) {
            diagnostics.warning(
                "npc-custom",
                path,
                Some(node.line),
                format!(
                    "speaker `{npc}` is neither a vanilla NPC nor a declared Tarkhan in `tarkhans.toml`"
                ),
            );
        }
    }
    if node.choices.len() > MAX_CHOICES {
        diagnostics.error(
            "choice-too-many",
            path,
            Some(node.line),
            format!(
                "node `{}` has {} choices; the dialogue panel renders at most {MAX_CHOICES} answer buttons (the maximum in the vanilla tables)",
                node.key,
                node.choices.len()
            ),
        );
    }
    if !node.choices.is_empty() {
        let dropped: Vec<String> = node
            .effects
            .iter()
            .filter(|effect| !matches!(effect, Effect::SetTrigger { .. }))
            .map(|effect| render_effect_token(effect, prefix))
            .collect();
        if !dropped.is_empty() {
            diagnostics.error(
                "effects-on-choice-node",
                path,
                Some(node.line),
                format!(
                    "node `{}` has answer buttons, so a node-level `do:` would have to ride in `<SCR>` next to `<ANS>` and the engine would drop it. Move `{}` either (a) onto a `choice` block (`choice ... {{ do: {{ ... }} -> ... }}`, runs whenever that button is clicked) or (b) into the target `@label` (runs only when that branch is taken). Only `flag.<name> = ...` writes can stay on the node (they emit `<TRG=...>` header tags)",
                    node.key,
                    dropped.join(", ")
                ),
            );
        }
    }
    validate_effects(path, &node.effects, diagnostics);
    if let Terminator::Explicit(target) = &node.terminator {
        validate_target(path, target, label_keys, diagnostics);
    }
}

fn validate_effects(path: &Path, effects: &[Effect], diagnostics: &mut Diagnostics) {
    for effect in effects {
        match effect {
            Effect::Loyalty { npc, line, .. } => {
                if !VANILLA_LOYALTY_NPCS.contains(&npc.as_str()) {
                    diagnostics.warning(
                        "loyalty-custom-npc",
                        path,
                        Some(*line),
                        format!(
                            "`loyalty({npc})` targets a non-vanilla NPC; requires the Highfleet-Events runtime DLL hook on `Dialog_ExecuteChoiceActions`"
                        ),
                    );
                }
            }
            Effect::JoinShip { design, line, .. } => {
                if design.is_empty() {
                    diagnostics.error(
                        "join-empty",
                        path,
                        Some(*line),
                        "`join(...)` ship design cannot be empty",
                    );
                }
            }
            Effect::AddTrigger { name, .. } => {
                diagnostics.warning(
                    "trigger-add-unverified",
                    path,
                    None,
                    format!(
                        "`flag.{name} += ...` emits `TRG_ADD={name}|...`, which appears only in a `Dialog_ExecuteChoiceActions` docstring and in no vanilla entry; verify it in game or set an absolute value with `flag.{name} = ...`"
                    ),
                );
            }
            _ => {}
        }
    }
}

fn validate_target(
    path: &Path,
    target: &Target,
    label_keys: &BTreeMap<String, String>,
    diagnostics: &mut Diagnostics,
) {
    if let Target::Label { name, line } = target {
        if !label_keys.contains_key(name) {
            diagnostics.error(
                "target-unknown-label",
                path,
                Some(*line),
                format!("unknown label `@{name}`"),
            );
        }
    }
}

fn fail_key_for(success_key: &str) -> String {
    format!("{success_key}_FAIL")
}

fn resolve_target_key(target: &Target, label_keys: &BTreeMap<String, String>) -> Option<String> {
    match target {
        Target::Label { name, .. } => label_keys.get(name).cloned(),
        Target::Stop { .. } => Some("STOP".to_string()),
        Target::Exit { .. } => Some("EXIT".to_string()),
        Target::External { key, .. } => Some(key.clone()),
    }
}

/// The literal destination token written in `<ANS=...,TARGET,...>` — HighFleet derives
/// `<target>_FAIL` from this token, so both `stop` and `exit` choices derive `EXIT_FAIL`.
fn choice_answer_target_key(
    target: &Target,
    label_keys: &BTreeMap<String, String>,
) -> Option<String> {
    match target {
        Target::Stop { .. } | Target::Exit { .. } => Some("EXIT".to_string()),
        target => resolve_target_key(target, label_keys),
    }
}

fn valid_trigger_namespace(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn validate_trigger(path: &Path, line: usize, trigger: &str, diagnostics: &mut Diagnostics) {
    match trigger {
        "scripted_only" | "city_arrival" => return,
        "campaign_start" | "intercom" => {
            diagnostics.warning(
                "event-trigger-unimplemented",
                path,
                Some(line),
                format!(
                    "`on: {trigger}` is a built-in trigger name that this runtime does NOT auto-dispatch yet: this event will NEVER fire on its own. It only appears if a code mod explicitly schedules it with `schedule_city_event(location, \"{trigger}\")` or opens it by name with `show_event` (or use `on: scripted_only` for manual scenes)"
                ),
            );
            return;
        }
        _ => {}
    }

    if let Some((namespace, name)) = trigger.split_once(':') {
        let valid = valid_trigger_namespace(namespace)
            && !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_graphic() && b != b':');
        if !valid {
            diagnostics.error(
                "event-trigger-invalid",
                path,
                Some(line),
                format!(
                    "invalid namespaced trigger `{trigger}`: expected `<namespace>:<trigger>` with an ASCII identifier namespace (e.g. `ccu:shelling_retaliation` or `custom(\"my_trigger\")`)"
                ),
            );
            return;
        }
        let bare = name;
        let spelling = if namespace == "custom" {
            format!("custom(\"{bare}\")")
        } else {
            trigger.to_string()
        };
        diagnostics.warning(
            "event-trigger-external",
            path,
            Some(line),
            format!(
                "`on: {spelling}` is an external trigger: hf_events does NOT fire external triggers automatically. This event runs only when an external mod calls `schedule_city_event(location, \"{trigger}\")` (or bare `\"{bare}\"`) on arrival, or when opened by name via `show_event`. Use `on: city_arrival` for automatic arrival rolling or `on: scripted_only` for manual scenes"
            ),
        );
        return;
    }

    if !valid_trigger_namespace(trigger) {
        diagnostics.error(
            "event-trigger-invalid",
            path,
            Some(line),
            format!(
                "invalid trigger `{trigger}`: use `city_arrival`, `scripted_only`, `custom(\"trigger_name\")`, or a namespaced `<mod>:<trigger>`"
            ),
        );
        return;
    }

    diagnostics.warning(
        "event-trigger-external",
        path,
        Some(line),
        format!(
            "`on: {trigger}` is a bare external trigger name: hf_events does NOT fire it automatically; it runs only when an external mod calls `schedule_city_event(location, \"{trigger}\")` or `show_event`. Bare external names remain supported for compatibility (`shelling_retaliation` is CCU's existing trigger); new packs can prefer `on: custom(\"{trigger}\")` or `on: <mod>:{trigger}` (both still match `\"{trigger}\"` in `schedule_city_event`)"
        ),
    );
}

#[allow(clippy::too_many_arguments)]
fn render_node(
    pack: &Pack,
    path: &Path,
    prefix: &str,
    language: &str,
    locale: Option<&Locale>,
    used_loc_keys: &mut BTreeSet<String>,
    node: &NodeDraft,
    next_key: Option<&str>,
    label_keys: &BTreeMap<String, String>,
    choice_targets: &[String],
    diagnostics: &mut Diagnostics,
) -> String {
    let mut out = String::new();

    match &node.kind {
        NodeKind::Card {
            title,
            image,
            music,
            sound,
            body,
        } => {
            if let Some(music) = music {
                out.push_str(&format!("<MUSIC={music}>"));
            }
            if let Some(sound) = sound {
                out.push_str(&format!("<SOUND={sound}>"));
            }
            render_header_effects(&mut out, &node.effects);
            let title_str = resolve_text(
                pack,
                path,
                language,
                locale,
                used_loc_keys,
                title,
                diagnostics,
            );
            let body_str = resolve_text(
                pack,
                path,
                language,
                locale,
                used_loc_keys,
                body,
                diagnostics,
            );
            out.push_str(&format!(
                "<EVENT_CARD>{{font=dinpro_48_black_blured}}{{color=4292005823}}{{align=2}}{title_str}@10 {{animation={image}}} @30{{font=dinpro_25_bold_blured}}{{shift=40}}{{align=0}}"
            ));
            if node.choices.is_empty() {
                out.push_str(&render_scr_tag(prefix, node, next_key, label_keys));
            }
            out.push_str(&body_str);
        }
        NodeKind::Say {
            speaker,
            side,
            attrs,
            body,
        } => {
            if let Some(npc) = speaker {
                out.push_str(&format!("<NPC={npc}>"));
            } else {
                out.push_str("<EVENT>");
            }
            if let Some(side) = side {
                out.push_str(&format!("<SIDE={}>", side.as_tag_value()));
            }
            render_presentation_attrs(&mut out, attrs);
            render_header_effects(&mut out, &node.effects);
            if node.choices.is_empty() {
                out.push_str(&render_scr_tag(prefix, node, next_key, label_keys));
            }
            let body_str = resolve_text(
                pack,
                path,
                language,
                locale,
                used_loc_keys,
                body,
                diagnostics,
            );
            out.push_str(&body_str);
        }
    }

    for (choice_index, choice) in node.choices.iter().enumerate() {
        let mut label_str = resolve_text(
            pack,
            path,
            language,
            locale,
            used_loc_keys,
            &choice.label,
            diagnostics,
        );
        if label_str.contains('|') || label_str.contains('>') {
            diagnostics.error(
                "choice-illegal-char",
                path,
                Some(choice.line),
                format!("choice text `{label_str}` cannot contain `|` or `>` (reserved by HighFleet `<ANS=...>` syntax)"),
            );
            label_str = label_str.replace('|', "/").replace('>', ")");
        }

        let target_str = choice_targets
            .get(choice_index)
            .cloned()
            .unwrap_or_else(|| "EXIT".to_string());
        let mut parts = vec![label_str, target_str];

        if let Some(pre) = &choice.precheck {
            parts.push(format!(
                "PRECHECK_{}={}",
                pre.trait_kind.tag_name(),
                pre.threshold
            ));
        }
        if let Some(checked) = &choice.check {
            parts.push(format!(
                "CHECK_{}={}",
                checked.check.trait_kind.tag_name(),
                checked.check.threshold
            ));
        }
        if let Some(dice) = &choice.dice {
            parts.push(format!("DICE={}", dice.chance));
        }
        for effect in &choice.effects {
            parts.push(render_effect_token(effect, prefix));
        }

        out.push_str("\n<ANS=");
        out.push_str(&parts.join("|"));
        out.push('>');
    }

    out
}

fn render_header_effects(out: &mut String, effects: &[Effect]) {
    for effect in effects {
        if let Effect::SetTrigger { name, value } = effect {
            out.push_str(&format!("<TRG={name}|{value}>"));
        }
    }
}

fn render_presentation_attrs(out: &mut String, attrs: &PresentationAttrs) {
    if let Some(bg) = &attrs.background {
        out.push_str(&format!("<BACKGROUND={bg}>"));
    }
    if attrs.background_off {
        out.push_str("<BACKGROUND_OFF>");
    }
    if let Some(illustration) = &attrs.illustration {
        out.push_str(&format!("<ILLUSTRATION={illustration}>"));
    }
    if let Some(music) = &attrs.music {
        out.push_str(&format!("<MUSIC={music}>"));
    }
    if let Some(sound) = &attrs.sound {
        out.push_str(&format!("<SOUND={sound}>"));
    }
    if let Some(ambient) = &attrs.ambient {
        out.push_str(&format!("<AMBIENT={ambient}>"));
    }
    if let Some(sprite_add) = &attrs.sprite_add {
        out.push_str(&format!("<SPRITE_ADD={sprite_add}>"));
    }
    if attrs.salute {
        out.push_str("<SALUTE>");
    }
    if attrs.approve {
        out.push_str("<APPROVE>");
    }
    if attrs.nospeak {
        out.push_str("<NOSPEAK>");
    }
    if attrs.nobottom {
        out.push_str("<NOBOTTOM>");
    }
    if let Some(shadow) = attrs.shadow {
        out.push_str(&format!("<SHADOW={shadow}>"));
    }
    if let Some(fadeaway) = attrs.fadeaway {
        out.push_str(&format!("<FADEAWAY={fadeaway}>"));
    }
}

fn render_scr_tag(
    prefix: &str,
    node: &NodeDraft,
    next_key: Option<&str>,
    label_keys: &BTreeMap<String, String>,
) -> String {
    let mut parts = Vec::new();
    match &node.terminator {
        Terminator::ImplicitFallthrough => {
            if let Some(next) = next_key {
                // If `next` matches implicit numbering `KEY_n -> KEY_{n+1}`, bare `CONTINUE` works,
                // OR explicit `CONTINUE|next` ALWAYS works regardless of numbering!
                // Emitting `CONTINUE|<next>` is strictly immune to numbering gaps.
                parts.push("CONTINUE".to_string());
                parts.push(next.to_string());
            } else {
                parts.push("STOP".to_string());
            }
        }
        Terminator::Explicit(Target::Stop { .. }) => parts.push("STOP".to_string()),
        Terminator::Explicit(Target::Exit { .. }) => parts.push("EXIT".to_string()),
        Terminator::Explicit(target) => {
            parts.push("CONTINUE".to_string());
            parts
                .push(resolve_target_key(target, label_keys).unwrap_or_else(|| "STOP".to_string()));
        }
    }

    for effect in &node.effects {
        if matches!(effect, Effect::SetTrigger { .. }) {
            continue;
        }
        parts.push(render_effect_token(effect, prefix));
    }

    format!("<SCR={}>", parts.join("|"))
}

fn banner_key(prefix: &str, loc_key: &str) -> String {
    format!("{prefix}_BANNER_{}", sanitize_key_part(loc_key))
}

fn collect_banner_loc_keys(items: &[Item], out: &mut BTreeMap<String, usize>) {
    for item in items {
        match item {
            Item::Label { items, .. } => collect_banner_loc_keys(items, out),
            Item::Choice { effects, .. } | Item::Do { effects, .. } => {
                for effect in effects {
                    if let Effect::Banner { loc_key, line } = effect {
                        out.entry(loc_key.clone()).or_insert(*line);
                    }
                }
            }
            Item::Card { .. } | Item::Say { .. } | Item::Jump { .. } => {}
        }
    }
}

fn render_effect_token(effect: &Effect, prefix: &str) -> String {
    match effect {
        Effect::Gold(delta) => format!("GOLD={delta}"),
        Effect::Moral(delta) => format!("MORAL={delta}"),
        Effect::Crew(delta) => format!("CREW={delta}"),
        Effect::Fuel(delta) => format!("FUEL={delta}"),
        Effect::FuelAll => "FUEL=ALL".to_string(),
        Effect::Intel(delta) => format!("INTEL={delta}"),
        Effect::NoMove(hours) => format!("NOMOVE={hours}"),
        Effect::NoRefuel => "NO_REFUEL".to_string(),
        Effect::NoRepair => "NO_REPAIR".to_string(),
        Effect::NoRest => "NO_REST".to_string(),
        Effect::NoShipworks => "NO_SHIPWORKS".to_string(),
        Effect::NoSupplies => "NO_SUPPLIES".to_string(),
        Effect::Banner { loc_key, .. } => format!("HFE_BANNER={}", banner_key(prefix, loc_key)),
        Effect::ContinueNativeEvent => "HFE_CONTINUE_NATIVE_EVENT".to_string(),
        Effect::CityFuel(tonnes) => format!("HFE_CITY_FUEL={tonnes}"),
        Effect::CityAmmoSet(count) => format!("HFE_CITY_AMMO={count}"),
        Effect::CityAmmoDivide(divisor) => format!("HFE_CITY_AMMO_DIV={divisor}"),
        Effect::CityRepairScale(percent) => format!("HFE_CITY_REPAIR_SCALE={percent}"),
        Effect::FleetParts(delta) => format!("HFE_FLEET_PARTS={delta}"),
        Effect::AmmoGift { label, count, .. } => format!("HFE_AMMO_GIFT={label}:{count}"),
        Effect::Wound(hours) => format!("WOUND={hours}"),
        Effect::TreasonHigh => "TREASON_HIGH".to_string(),
        Effect::TraitDelta { trait_kind, delta } => format!("{}={delta}", trait_kind.tag_name()),
        Effect::TraitLevel { trait_kind, delta } => {
            format!("LEVEL_{}={delta}", trait_kind.tag_name())
        }
        Effect::Loyalty { npc, delta, .. } => format!("{npc}={delta}"),
        Effect::JoinShip {
            design,
            npc: Some(npc),
            ..
        } => format!("JOIN={design},{npc}"),
        Effect::JoinShip {
            design, npc: None, ..
        } => format!("JOIN={design}"),
        Effect::LeaveNpc { npc, .. } => format!("LEAVE={npc}"),
        Effect::SetTrigger { name, value } => format!("TRG={name}|{value}"),
        Effect::AddTrigger { name, delta } => format!("TRG_ADD={name}|{delta}"),
        Effect::Raw(raw) => raw.clone(),
    }
}

fn resolve_text(
    pack: &Pack,
    path: &Path,
    language: &str,
    locale: Option<&Locale>,
    used_loc_keys: &mut BTreeSet<String>,
    text_ref: &TextRef,
    diagnostics: &mut Diagnostics,
) -> String {
    let raw = match text_ref {
        TextRef::Inline { text, .. } => text.clone(),
        TextRef::LocKey { key, line } => {
            used_loc_keys.insert(key.clone());
            let direct = locale.and_then(|map| map.get(key));
            let primary = pack.primary_language();
            let fallback = if direct.is_none() && language != primary {
                pack.locales.get(primary).and_then(|map| map.get(key))
            } else {
                None
            };
            match (direct, fallback) {
                (Some(value), _) => value.clone(),
                (None, Some(value)) => {
                    diagnostics.warning(
                        "loc-fallback",
                        pack.root.join("loc").join(format!("{language}.toml")),
                        None,
                        format!(
                            "key `${key}` is missing in loc/{language}.toml; falling back to loc/{primary}.toml text (referenced at {}:{line})",
                            path.display()
                        ),
                    );
                    value.clone()
                }
                (None, None) => {
                    diagnostics.error(
                        "loc-unresolved",
                        path,
                        Some(*line),
                        format!(
                            "missing key `${key}` in `loc/{language}.toml` (also absent from primary `loc/{primary}.toml`)"
                        ),
                    );
                    format!("[MISSING:{key}]")
                }
            }
        }
    };
    transform_inline_markup(path, text_ref.line(), &raw, diagnostics)
}

/// Rewrites `{color=#RRGGBB}` / `{color=#AARRGGBB}` hex color shorthands into the decimal
/// ARGB `u32` expected by HighFleet's rich-text renderer (`{color=4292005823}`), and flattens
/// literal newlines (`LoadDialogue` strips `\n` without inserting a space!).
fn transform_inline_markup(
    path: &Path,
    line: usize,
    input: &str,
    diagnostics: &mut Diagnostics,
) -> String {
    let normalized = normalize_prose_whitespace(input);
    let mut output = String::with_capacity(normalized.len());
    let mut rest = normalized.as_str();

    while let Some(pos) = rest.find("{color=#") {
        output.push_str(&rest[..pos]);
        let after_prefix = &rest[pos + "{color=#".len()..];
        let Some(end_brace) = after_prefix.find('}') else {
            diagnostics.error(
                "markup-color",
                path,
                Some(line),
                "unclosed `{color=#...` markup tag",
            );
            output.push_str(&rest[pos..]);
            return output;
        };
        let hex = &after_prefix[..end_brace];
        match parse_argb_hex(hex) {
            Some(argb) => output.push_str(&format!("{{color={argb}}}")),
            None => {
                diagnostics.error(
                    "markup-color",
                    path,
                    Some(line),
                    format!("invalid hex color `#{hex}` (expected `#RRGGBB` or `#AARRGGBB`)"),
                );
                output.push_str(&format!("{{color=#{hex}}}"));
            }
        }
        rest = &after_prefix[end_brace + 1..];
    }
    output.push_str(rest);

    if output.contains('#') {
        diagnostics.error(
            "text-hash",
            path,
            Some(line),
            "dialogue text cannot contain `#` (`LoadDialogue` splits entries on every `#` byte!)",
        );
    }

    if output.contains('<') || output.contains('>') {
        diagnostics.error(
            "text-angle",
            path,
            Some(line),
            "dialogue text cannot contain raw `<` or `>`: the renderer parses them as presentation tags",
        );
    }

    output
}

fn normalize_prose_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, part) in input.lines().enumerate() {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if idx > 0 && !out.is_empty() {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
    out
}

fn parse_argb_hex(hex: &str) -> Option<u32> {
    match hex.len() {
        6 => {
            let rgb = u32::from_str_radix(hex, 16).ok()?;
            Some(0xFF00_0000 | rgb)
        }
        8 => u32::from_str_radix(hex, 16).ok(),
        _ => None,
    }
}

pub fn encoding_for_language(language: &str) -> Option<&'static Encoding> {
    match language {
        "en" => Some(WINDOWS_1252),
        "ru" => Some(WINDOWS_1251),
        _ => None,
    }
}

fn check_codepage(
    path: &Path,
    line: usize,
    language: &str,
    key: &str,
    value: &str,
    diagnostics: &mut Diagnostics,
) {
    let Some(encoding) = encoding_for_language(language) else {
        return;
    };
    let (_, _, had_unmappable) = encoding.encode(value);
    if had_unmappable {
        diagnostics.error(
            "codepage-unmappable",
            path,
            Some(line),
            format!(
                "entry `{key}` ({language}) contains characters that cannot be encoded in {}",
                encoding.name()
            ),
        );
    }
}

pub(crate) fn sanitize_key_part(raw: &str) -> String {
    raw.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}
