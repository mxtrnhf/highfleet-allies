use std::path::Path;

use crate::ast::{
    CheckedTrait, DiceRoll, Effect, EventDef, FileAst, Item, PresentationAttrs, Side, Target,
    TextRef, Trait, TraitCheck,
};
use crate::diagnostic::Diagnostics;
use crate::lexer::{lex, Token, TokenKind};

pub fn parse_file(path: &Path, source: &str, diagnostics: &mut Diagnostics) -> FileAst {
    let tokens = lex(path, source, diagnostics);
    let mut parser = Parser {
        path,
        tokens: &tokens,
        cursor: 0,
        diagnostics,
    };
    parser.parse_root()
}

struct Parser<'a> {
    path: &'a Path,
    tokens: &'a [Token],
    cursor: usize,
    diagnostics: &'a mut Diagnostics,
}

impl<'a> Parser<'a> {
    fn parse_root(&mut self) -> FileAst {
        let mut namespace = None;
        let mut events = Vec::new();

        while !self.at_eof() {
            if self.eat_ident("namespace") {
                let line = self.prev_line();
                if let Some(name) = self.expect_ident("expected namespace identifier") {
                    if namespace.is_some() {
                        self.error(
                            line,
                            "parse-namespace-dup",
                            "duplicate `namespace` declaration",
                        );
                    }
                    namespace = Some(name);
                }
                self.eat(&TokenKind::Semi);
                continue;
            }

            if self.eat_ident("event") {
                if let Some(event) = self.parse_event() {
                    events.push(event);
                }
                continue;
            }

            let token = self.peek().clone();
            self.error(
                token.line,
                "parse-top",
                format!(
                    "expected `namespace` or `event`, found {}",
                    describe(&token.kind)
                ),
            );
            self.advance();
        }

        FileAst {
            path: self.path.to_path_buf(),
            namespace,
            events,
        }
    }

    fn parse_event(&mut self) -> Option<EventDef> {
        let line = self.prev_line();
        let name = self.expect_ident("expected event name after `event`")?;
        if !self.expect(&TokenKind::LBrace, "expected `{` after event name") {
            return None;
        }

        let mut trigger = None;
        let mut weight = None;
        let mut max_fires = None;
        let mut cooldown_days = None;
        let mut items = Vec::new();

        while !self.at_eof() && !self.check(&TokenKind::RBrace) {
            if self.check_header_field("on") {
                let field_line = self.peek().line;
                self.advance();
                self.advance();
                if let Some(value) = self.parse_trigger_value(field_line) {
                    if trigger.is_some() {
                        self.error(field_line, "parse-dup-field", "duplicate `on:` in event");
                    }
                    trigger = Some(value);
                }
                self.eat(&TokenKind::Semi);
                continue;
            }
            if self.check_header_field("weight") {
                let field_line = self.peek().line;
                self.advance();
                self.advance();
                if let Some(value) =
                    self.expect_nonneg_u32("expected non-negative integer after `weight:`")
                {
                    if weight.is_some() {
                        self.error(
                            field_line,
                            "parse-dup-field",
                            "duplicate `weight:` in event",
                        );
                    }
                    weight = Some(value);
                }
                self.eat(&TokenKind::Semi);
                continue;
            }
            if self.check_header_field("max_fires") {
                let field_line = self.peek().line;
                self.advance();
                self.advance();
                if let Some(value) =
                    self.expect_nonneg_u32("expected non-negative integer after `max_fires:`")
                {
                    if max_fires.is_some() {
                        self.error(
                            field_line,
                            "parse-dup-field",
                            "duplicate `max_fires:` in event",
                        );
                    }
                    max_fires = Some(value);
                }
                self.eat(&TokenKind::Semi);
                continue;
            }
            if self.check_header_field("cooldown_days") {
                let field_line = self.peek().line;
                self.advance();
                self.advance();
                if let Some(value) =
                    self.expect_nonneg_u32("expected non-negative integer after `cooldown_days:`")
                {
                    if cooldown_days.is_some() {
                        self.error(
                            field_line,
                            "parse-dup-field",
                            "duplicate `cooldown_days:` in event",
                        );
                    }
                    cooldown_days = Some(value);
                }
                self.eat(&TokenKind::Semi);
                continue;
            }

            if let Some(item) = self.parse_item(true) {
                items.push(item);
            }
        }

        self.expect(&TokenKind::RBrace, "expected `}` to close event");

        Some(EventDef {
            name,
            line,
            trigger,
            weight,
            max_fires,
            cooldown_days,
            items,
        })
    }

    fn parse_item(&mut self, allow_labels: bool) -> Option<Item> {
        let token = self.peek().clone();
        match &token.kind {
            TokenKind::Label(name) => {
                let name = name.clone();
                self.advance();
                if !allow_labels {
                    self.error(
                        token.line,
                        "parse-nested-label",
                        "`@label` blocks cannot nest inside another `@label`",
                    );
                }
                if !self.expect(&TokenKind::LBrace, "expected `{` after `@label`") {
                    return None;
                }
                let mut inner = Vec::new();
                while !self.at_eof() && !self.check(&TokenKind::RBrace) {
                    if let Some(item) = self.parse_item(false) {
                        inner.push(item);
                    }
                }
                self.expect(&TokenKind::RBrace, "expected `}` to close `@label`");
                Some(Item::Label {
                    name,
                    line: token.line,
                    items: inner,
                })
            }
            TokenKind::Ident(word) if word == "card" => {
                self.advance();
                self.parse_card(token.line)
            }
            TokenKind::Ident(word) if word == "say" => {
                self.advance();
                self.parse_say(token.line)
            }
            TokenKind::Ident(word) if word == "narrate" => {
                self.advance();
                self.parse_narrate(token.line)
            }
            TokenKind::Ident(word) if word == "choice" => {
                self.advance();
                self.parse_choice(token.line)
            }
            TokenKind::Ident(word) if word == "do" => {
                self.advance();
                self.eat(&TokenKind::Colon);
                let effects = self.parse_effect_block()?;
                Some(Item::Do {
                    line: token.line,
                    effects,
                })
            }
            TokenKind::Arrow => {
                self.advance();
                let target = self.parse_target()?;
                self.eat(&TokenKind::Semi);
                Some(Item::Jump {
                    line: token.line,
                    target,
                })
            }
            _ => {
                self.error(
                    token.line,
                    "parse-item",
                    format!(
                        "expected `card`, `say`, `narrate`, `choice`, `do`, `->`, or `@label`, found {}",
                        describe(&token.kind)
                    ),
                );
                self.sync_item();
                None
            }
        }
    }

    fn parse_card(&mut self, line: usize) -> Option<Item> {
        let mut title = None;
        let mut image = None;
        let mut music = None;
        let mut sound = None;

        while !self.at_eof() && !self.check(&TokenKind::LBrace) {
            let attr_line = self.peek().line;
            let Some(key) = self.expect_ident(
                "expected card attribute (`title`, `image`, `music`, `sound`) or `{`",
            ) else {
                self.sync_to_brace();
                break;
            };
            if !self.expect(&TokenKind::Eq, "expected `=` after card attribute") {
                break;
            }
            match key.as_str() {
                "title" => title = self.parse_text_ref(),
                "image" => {
                    image = self.expect_ident_or_string("expected animation name after `image=`")
                }
                "music" => {
                    music = self.expect_ident_or_string("expected music name after `music=`")
                }
                "sound" => {
                    sound = self.expect_ident_or_string("expected sound name after `sound=`")
                }
                other => {
                    self.error(
                        attr_line,
                        "parse-card-attr",
                        format!("unknown card attribute `{other}`"),
                    );
                    self.advance();
                }
            }
        }

        let body = self.parse_body_block()?;
        let Some(title) = title else {
            self.error(line, "parse-card-title", "`card` requires `title=...`");
            return None;
        };
        let image = image.unwrap_or_else(|| "event_noimage".to_string());

        Some(Item::Card {
            line,
            title,
            image,
            music,
            sound,
            body,
        })
    }

    fn parse_say(&mut self, line: usize) -> Option<Item> {
        let speaker = self.expect_ident("expected NPC identifier after `say`")?;
        let side = self.eat_side();
        let attrs = self.parse_presentation_attrs();
        let body = self.parse_body_block()?;
        Some(Item::Say {
            line,
            speaker: Some(speaker),
            side,
            attrs,
            body,
        })
    }

    fn parse_narrate(&mut self, line: usize) -> Option<Item> {
        let attrs = self.parse_presentation_attrs();
        let body = self.parse_body_block()?;
        Some(Item::Say {
            line,
            speaker: None,
            side: None,
            attrs,
            body,
        })
    }

    fn eat_side(&mut self) -> Option<Side> {
        match &self.peek().kind {
            TokenKind::Ident(word) if word == "left" => {
                self.advance();
                Some(Side::Left)
            }
            TokenKind::Ident(word) if word == "center" => {
                self.advance();
                Some(Side::Center)
            }
            TokenKind::Ident(word) if word == "right" => {
                self.advance();
                Some(Side::Right)
            }
            _ => None,
        }
    }

    fn parse_presentation_attrs(&mut self) -> PresentationAttrs {
        let mut attrs = PresentationAttrs::default();
        if !self.eat(&TokenKind::LBracket) {
            return attrs;
        }

        while !self.at_eof() && !self.check(&TokenKind::RBracket) {
            let line = self.peek().line;
            let Some(name) = self.expect_ident("expected presentation attribute inside `[...]`")
            else {
                break;
            };
            match name.as_str() {
                "salute" => attrs.salute = true,
                "approve" => attrs.approve = true,
                "nospeak" => attrs.nospeak = true,
                "nobottom" => attrs.nobottom = true,
                "background_off" => attrs.background_off = true,
                "shadow" => {
                    attrs.shadow = if self.eat(&TokenKind::Eq) {
                        self.expect_int("expected integer after `shadow=`")
                    } else {
                        Some(1)
                    };
                }
                "fadeaway" => {
                    attrs.fadeaway = if self.eat(&TokenKind::Eq) {
                        self.expect_int("expected integer after `fadeaway=`")
                    } else {
                        Some(1)
                    };
                }
                "bg" | "background" => {
                    if self.expect(&TokenKind::Eq, "expected `=` after `background`") {
                        attrs.background = self.expect_ident_or_string("expected background name");
                    }
                }
                "music" => {
                    if self.expect(&TokenKind::Eq, "expected `=` after `music`") {
                        attrs.music = self.expect_ident_or_string("expected music name");
                    }
                }
                "sound" => {
                    if self.expect(&TokenKind::Eq, "expected `=` after `sound`") {
                        attrs.sound = self.expect_ident_or_string("expected sound name");
                    }
                }
                "ambient" => {
                    if self.expect(&TokenKind::Eq, "expected `=` after `ambient`") {
                        attrs.ambient = self.expect_ident_or_string("expected ambient name");
                    }
                }
                "illustration" => {
                    if self.expect(&TokenKind::Eq, "expected `=` after `illustration`") {
                        attrs.illustration = match &self.peek().kind {
                            TokenKind::Int(value) => {
                                let value = *value;
                                self.advance();
                                Some(value.to_string())
                            }
                            _ => self.expect_ident_or_string("expected illustration value"),
                        };
                    }
                }
                "sprite" | "sprite_add" => {
                    if self.expect(&TokenKind::Eq, "expected `=` after `sprite_add`") {
                        attrs.sprite_add = self.expect_ident_or_string("expected sprite suffix");
                    }
                }
                other => {
                    self.error(
                        line,
                        "parse-attr",
                        format!("unknown presentation attribute `{other}`"),
                    );
                }
            }
            self.eat(&TokenKind::Comma);
        }

        self.expect(
            &TokenKind::RBracket,
            "expected `]` after presentation attributes",
        );
        attrs
    }

    fn parse_body_block(&mut self) -> Option<TextRef> {
        if !self.expect(&TokenKind::LBrace, "expected `{` before text block") {
            return None;
        }
        let text = self.parse_text_ref();
        self.expect(&TokenKind::RBrace, "expected `}` after text block");
        text
    }

    fn parse_trigger_value(&mut self, line: usize) -> Option<String> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::String(value) => {
                self.advance();
                Some(value)
            }
            TokenKind::Ident(word) => {
                self.advance();
                if word == "custom" && self.check(&TokenKind::LParen) {
                    self.advance();
                    let name = self
                        .expect_string("expected trigger name string inside `custom(\"...\")`")?;
                    if !self.expect(
                        &TokenKind::RParen,
                        "expected `)` after `custom(\"...\")` trigger name",
                    ) {
                        return None;
                    }
                    if name.is_empty()
                        || !name.bytes().all(|byte| byte.is_ascii_graphic())
                        || name.contains(':')
                    {
                        self.error(
                            line,
                            "parse-trigger",
                            "`custom(\"...\")` expects a non-empty ASCII trigger name without whitespace or `:` (use `namespace:name` for a namespaced trigger)",
                        );
                        return None;
                    }
                    return Some(format!("custom:{name}"));
                }
                if self.eat(&TokenKind::Colon) {
                    let name = self.expect_ident_or_string(
                        "expected trigger name after `:` in namespaced trigger",
                    )?;
                    return Some(format!("{word}:{name}"));
                }
                Some(word)
            }
            _ => {
                self.error(
                    token.line,
                    "parse-value",
                    format!(
                        "expected trigger name after `on:`, found {}",
                        describe(&token.kind)
                    ),
                );
                None
            }
        }
    }

    fn parse_choice(&mut self, line: usize) -> Option<Item> {
        let label = self.parse_text_ref()?;
        let braced = self.eat(&TokenKind::LBrace);
        let mut precheck = None;
        let mut check = None;
        let mut dice = None;
        let mut effects = Vec::new();
        let mut branch_target: Option<Target> = None;
        let mut gate_line: Option<usize> = None;

        while !self.at_eof() && !self.check(&TokenKind::RBrace) {
            if self.check(&TokenKind::Arrow) {
                if branch_target.is_some() {
                    let arrow_line = self.peek().line;
                    self.error(
                        arrow_line,
                        "parse-choice-dup-target",
                        "`choice` already has a target from `roll`/`if`; remove the extra trailing `->` target",
                    );
                    self.advance();
                    let _ = self.parse_target();
                    self.eat(&TokenKind::Semi);
                }
                break;
            }
            if branch_target.is_some() && !braced && !self.at_ident("do") {
                break;
            }

            let clause_line = self.peek().line;
            if self.at_ident("when") || self.at_ident("require") {
                let is_require = self.at_ident("require");
                self.advance();
                if is_require {
                    self.warning(
                        clause_line,
                        "deprecated-syntax",
                        "`require:` is a deprecated alias and will be removed in 0.13.0; write `when trait.<name> >= <n>` (hides the button unless the threshold is met)",
                    );
                }
                self.eat(&TokenKind::Colon);
                let parsed = self.parse_trait_check(clause_line);
                if precheck.is_some() {
                    self.error(
                        clause_line,
                        "parse-choice-dup",
                        "duplicate `when`/`require:` visibility check on the same choice",
                    );
                }
                precheck = parsed;
                continue;
            }
            if self.at_ident("if") {
                self.advance();
                self.eat(&TokenKind::Colon);
                let Some(parsed) = self.parse_trait_check(clause_line) else {
                    break;
                };
                if !self.expect(
                    &TokenKind::Arrow,
                    "expected `-> @success` after `if` condition",
                ) {
                    break;
                }
                let Some(target) = self.parse_target() else {
                    break;
                };
                if !self.eat_ident("else") {
                    self.error(
                        clause_line,
                        "parse-if-else",
                        "expected `else -> @fail` after the `if` target: write `if trait.<name> >= <n> -> @ok else -> @fail`",
                    );
                    break;
                }
                if !self.expect(&TokenKind::Arrow, "expected `->` after `else`") {
                    break;
                }
                let Some(fail_label) = self.expect_label_name("expected `@label` after `else ->`")
                else {
                    break;
                };
                self.eat(&TokenKind::Semi);
                if check.is_some() || dice.is_some() {
                    self.error(
                        clause_line,
                        "parse-choice-dup",
                        "choice already has a branch gate (`if`/`roll`/`test:`/`dice:`); combine prechecks with `when`, or split branches across two nodes",
                    );
                } else {
                    check = Some(CheckedTrait {
                        check: parsed,
                        on_fail: fail_label,
                        line: clause_line,
                    });
                }
                if gate_line.is_none() {
                    gate_line = Some(clause_line);
                }
                branch_target = Some(target);
                continue;
            }
            if self.at_ident("roll") || self.at_ident("chance") {
                self.advance();
                self.eat(&TokenKind::Colon);
                let Some(chance_raw) = self.expect_int("expected percentage (1..99) after `roll`")
                else {
                    break;
                };
                self.eat(&TokenKind::Percent);
                if !(1..=99).contains(&chance_raw) {
                    self.error(
                        clause_line,
                        "parse-dice-range",
                        "`roll` percentage must be between 1 and 99",
                    );
                }
                let chance = chance_raw.clamp(1, 99) as u8;
                if !self.expect(
                    &TokenKind::Arrow,
                    "expected `-> @success` after `roll` percentage",
                ) {
                    break;
                }
                let Some(target) = self.parse_target() else {
                    break;
                };
                if !self.eat_ident("else") {
                    self.error(
                        clause_line,
                        "parse-roll-else",
                        "expected `else -> @fail` after the `roll` target: write `roll <1..99>% -> @ok else -> @fail`",
                    );
                    break;
                }
                if !self.expect(&TokenKind::Arrow, "expected `->` after `else`") {
                    break;
                }
                let Some(fail_label) = self.expect_label_name("expected `@label` after `else ->`")
                else {
                    break;
                };
                self.eat(&TokenKind::Semi);
                if check.is_some() || dice.is_some() {
                    self.error(
                        clause_line,
                        "parse-choice-dup",
                        "choice already has a branch gate (`if`/`roll`/`test:`/`dice:`); a single choice cannot route both a trait check and a dice roll through `<target>_FAIL`",
                    );
                } else {
                    dice = Some(DiceRoll {
                        chance,
                        on_fail: fail_label,
                        line: clause_line,
                    });
                }
                if gate_line.is_none() {
                    gate_line = Some(clause_line);
                }
                branch_target = Some(target);
                continue;
            }
            if self.at_ident("test") {
                self.advance();
                self.warning(
                    clause_line,
                    "deprecated-syntax",
                    "`test:` is a deprecated alias and will be removed in 0.13.0; write `if trait.<name> >= <n> -> @ok else -> @fail`",
                );
                self.eat(&TokenKind::Colon);
                let Some(parsed) = self.parse_trait_check(clause_line) else {
                    break;
                };
                if !self.eat_ident("on_fail") {
                    self.error(
                        clause_line,
                        "parse-check-fail",
                        "`test:` needs `on_fail -> @label` (or migrate to `if ... -> @ok else -> @fail`): a failed check jumps to `<target>_FAIL`",
                    );
                    break;
                }
                if !self.expect(&TokenKind::Arrow, "expected `->` after `on_fail`") {
                    break;
                }
                let Some(fail_label) =
                    self.expect_label_name("expected `@label` after `on_fail ->`")
                else {
                    break;
                };
                if check.is_some() {
                    self.error(
                        clause_line,
                        "parse-choice-dup",
                        "duplicate `test:`/`if` branch check on the same choice",
                    );
                }
                check = Some(CheckedTrait {
                    check: parsed,
                    on_fail: fail_label,
                    line: clause_line,
                });
                if gate_line.is_none() {
                    gate_line = Some(clause_line);
                }
                continue;
            }
            if self.at_ident("dice") {
                self.advance();
                self.warning(
                    clause_line,
                    "deprecated-syntax",
                    "`dice:` is a deprecated alias and will be removed in 0.13.0; write `roll <pct>% -> @ok else -> @fail` (choice `do:` always runs on click, before the roll)",
                );
                self.eat(&TokenKind::Colon);
                let Some(chance_raw) = self.expect_int("expected percentage (1..99) after `dice:`")
                else {
                    break;
                };
                self.eat(&TokenKind::Percent);
                if !(1..=99).contains(&chance_raw) {
                    self.error(
                        clause_line,
                        "parse-dice-range",
                        "`dice` percentage must be between 1 and 99",
                    );
                }
                let chance = chance_raw.clamp(1, 99) as u8;
                if !self.eat_ident("on_fail") {
                    self.error(
                        clause_line,
                        "parse-dice-fail",
                        "expected `on_fail -> @label` after `dice` percentage (or migrate to `roll P% -> @ok else -> @fail`)",
                    );
                    break;
                }
                if !self.expect(&TokenKind::Arrow, "expected `->` after `on_fail`") {
                    break;
                }
                let Some(fail_label) =
                    self.expect_label_name("expected `@label` after `on_fail ->`")
                else {
                    break;
                };
                if dice.is_some() {
                    self.error(
                        clause_line,
                        "parse-choice-dup",
                        "duplicate `dice:`/`roll` branch gate on the same choice",
                    );
                }
                dice = Some(DiceRoll {
                    chance,
                    on_fail: fail_label,
                    line: clause_line,
                });
                if gate_line.is_none() {
                    gate_line = Some(clause_line);
                }
                continue;
            }
            if self.eat_ident("do") {
                if let Some(gate) = gate_line {
                    self.warning(
                        clause_line,
                        "choice-do-after-gate",
                        format!(
                            "`do:` at line {clause_line} comes after a branch gate at line {gate}, but choice-level `do:` ALWAYS runs on button click before `if`/`roll` branching — not only on success. Move `do:` above the gate line, or put success-only effects in the `@success` target label"
                        ),
                    );
                }
                self.eat(&TokenKind::Colon);
                if let Some(mut block) = self.parse_effect_block() {
                    effects.append(&mut block);
                }
                continue;
            }

            let found = self.peek().clone();
            self.error(
                found.line,
                "parse-choice",
                format!(
                    "expected `when`, `if`, `roll`, `do:`, or `->` in choice, found {}",
                    describe(&found.kind)
                ),
            );
            break;
        }

        let target = match branch_target {
            Some(target) => target,
            None => {
                if !self.expect(
                    &TokenKind::Arrow,
                    "expected `->` target at end of `choice` (or use `roll P% -> @ok else -> @fail` / `if trait.X >= N -> @ok else -> @fail`)",
                ) {
                    return None;
                }
                self.parse_target()?
            }
        };
        self.eat(&TokenKind::Semi);
        if braced {
            self.expect(&TokenKind::RBrace, "expected `}` to close `choice`");
        }

        Some(Item::Choice {
            line,
            label,
            precheck,
            check,
            dice,
            effects,
            target,
        })
    }

    fn parse_trait_check(&mut self, line: usize) -> Option<TraitCheck> {
        let raw = self.expect_ident("expected `trait.<name>`")?;
        let trait_name = raw.strip_prefix("trait.").unwrap_or(&raw);
        let Some(trait_kind) = Trait::parse(trait_name) else {
            self.error(line, "parse-trait", format!("unknown trait `{raw}`"));
            return None;
        };
        if self.eat(&TokenKind::Ge) {
            // Explicit `>=` matches HighFleet PRECHECK_*/CHECK_* "at least N" semantics.
        } else if self.eat(&TokenKind::Eq) {
            self.warning(
                line,
                "deprecated-syntax",
                format!(
                    "`{raw} = ...` looks like equality, but HighFleet trait gates test `>=` (at least N); write `{raw} >= ...` (`=` spelling is deprecated and will be removed in 0.13.0)"
                ),
            );
        } else {
            let token_line = self.peek().line;
            self.error(
                token_line,
                "parse-expect",
                format!(
                    "expected `>=` after `{raw}` in trait check (HighFleet trait gates test `>=`, i.e. at least N)"
                ),
            );
            return None;
        }
        let threshold = self.expect_int("expected trait threshold integer (e.g. `2` or `-2`)")?;
        Some(TraitCheck {
            trait_kind,
            threshold,
        })
    }

    fn parse_effect_block(&mut self) -> Option<Vec<Effect>> {
        if !self.expect(&TokenKind::LBrace, "expected `{` to start effect block") {
            return None;
        }
        let mut effects = Vec::new();
        while !self.at_eof() && !self.check(&TokenKind::RBrace) {
            if let Some(effect) = self.parse_effect() {
                effects.push(effect);
            }
            let _ = self.eat(&TokenKind::Semi) || self.eat(&TokenKind::Comma);
        }
        self.expect(&TokenKind::RBrace, "expected `}` to close effect block");
        Some(effects)
    }

    fn parse_effect(&mut self) -> Option<Effect> {
        let line = self.peek().line;
        let head = self.expect_ident("expected effect name inside `do { ... }`")?;

        if let Some(trait_name) = head.strip_prefix("trait.") {
            let Some(trait_kind) = Trait::parse(trait_name) else {
                self.error(line, "parse-trait", format!("unknown trait `{trait_name}`"));
                return None;
            };
            let delta = self.parse_signed_delta()?;
            return Some(Effect::TraitDelta { trait_kind, delta });
        }

        if let Some(trait_name) = head.strip_prefix("medal.") {
            let Some(trait_kind) = Trait::parse(trait_name) else {
                self.error(
                    line,
                    "parse-trait",
                    format!("unknown medal trait `{trait_name}`"),
                );
                return None;
            };
            let delta = self.parse_signed_delta()?;
            return Some(Effect::TraitLevel { trait_kind, delta });
        }

        if let Some(flag_name) = head.strip_prefix("flag.") {
            if self.eat(&TokenKind::Eq) {
                let value = self.expect_int("expected integer after `flag.<name> =`")?;
                return Some(Effect::SetTrigger {
                    name: flag_name.to_string(),
                    value,
                });
            }
            let delta = self.parse_signed_delta()?;
            return Some(Effect::AddTrigger {
                name: flag_name.to_string(),
                delta,
            });
        }

        match head.as_str() {
            "gold" => Some(Effect::Gold(self.parse_signed_delta()?)),
            "moral" | "morale" => Some(Effect::Moral(self.parse_signed_delta()?)),
            "crew" => Some(Effect::Crew(self.parse_signed_delta()?)),
            "fuel" => {
                if self.eat_ident("all") {
                    Some(Effect::FuelAll)
                } else {
                    Some(Effect::Fuel(self.parse_signed_delta()?))
                }
            }
            "intel" => Some(Effect::Intel(self.parse_signed_delta()?)),
            "no_refuel" => Some(Effect::NoRefuel),
            "no_repair" => Some(Effect::NoRepair),
            "no_rest" => Some(Effect::NoRest),
            "no_shipworks" => Some(Effect::NoShipworks),
            "no_supplies" => Some(Effect::NoSupplies),
            "banner" => {
                self.expect(&TokenKind::LParen, "expected `(` after `banner`");
                let loc_key = match self.peek().kind.clone() {
                    TokenKind::LocRef(key) => {
                        self.advance();
                        key
                    }
                    _ => {
                        self.error(
                            line,
                            "parse-banner",
                            "`banner` expects a localization reference like `banner($denial.fuel_result)`",
                        );
                        return None;
                    }
                };
                self.expect(&TokenKind::RParen, "expected `)` after `banner($...)`");
                Some(Effect::Banner { loc_key, line })
            }
            "continue_native_event" => Some(Effect::ContinueNativeEvent),
            "city_fuel" => {
                if !self.expect(&TokenKind::Eq, "expected `=` after `city_fuel`") {
                    return None;
                }
                let tonnes = self.expect_nonneg_u32("expected city fuel reserve in tonnes")?;
                Some(Effect::CityFuel(tonnes))
            }
            "city_ammo" => {
                if self.eat(&TokenKind::SlashEq) {
                    let divisor = self.expect_nonneg_u32("expected divisor after `city_ammo /=")?;
                    if divisor == 0 {
                        self.error(
                            line,
                            "parse-divide",
                            "`city_ammo /=` divisor must be positive",
                        );
                        return None;
                    }
                    Some(Effect::CityAmmoDivide(divisor))
                } else if self.eat(&TokenKind::Eq) {
                    let count = self.expect_nonneg_u32("expected count after `city_ammo =`")?;
                    Some(Effect::CityAmmoSet(count))
                } else {
                    let token = self.peek().clone();
                    self.error(
                        token.line,
                        "parse-assignment",
                        format!(
                            "expected `=` or `/=` after `city_ammo`, found {}",
                            describe(&token.kind)
                        ),
                    );
                    None
                }
            }
            "city_repair_scale" => {
                self.expect(&TokenKind::LParen, "expected `(` after `city_repair_scale`");
                let percent =
                    self.expect_nonneg_u32("expected percentage inside `city_repair_scale(...)`")?;
                self.expect(
                    &TokenKind::RParen,
                    "expected `)` after `city_repair_scale(...)`",
                );
                Some(Effect::CityRepairScale(percent))
            }
            "fleet_parts" => Some(Effect::FleetParts(self.parse_signed_delta()?)),
            "ammo_gift" => {
                self.expect(&TokenKind::LParen, "expected `(` after `ammo_gift`");
                let label = self.expect_string(
                    "expected an ammo caliber label like \"130mm\" inside `ammo_gift(...)`",
                )?;
                if label.is_empty()
                    || !label.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
                    })
                {
                    self.error(
                        line,
                        "parse-ammo-label",
                        "`ammo_gift(...)` label must be a non-empty ASCII caliber token (letters, digits, `_`, `-`, `.`)",
                    );
                    return None;
                }
                self.expect(
                    &TokenKind::Comma,
                    "expected `,` between label and count in `ammo_gift(...)`",
                );
                let count =
                    self.expect_nonneg_u32("expected positive shell count in `ammo_gift(...)`")?;
                self.expect(&TokenKind::RParen, "expected `)` after `ammo_gift(...)`");
                Some(Effect::AmmoGift { label, count, line })
            }
            "wound" => {
                let hours = if self.eat(&TokenKind::LParen) {
                    let value = self.expect_nonneg_u32("expected hours inside `wound(...)`")?;
                    self.expect(&TokenKind::RParen, "expected `)` after `wound(...)`");
                    value
                } else if self.eat(&TokenKind::Eq) {
                    self.expect_nonneg_u32("expected hours after `wound=`")?
                } else {
                    24
                };
                Some(Effect::Wound(hours))
            }
            "treason_high" => Some(Effect::TreasonHigh),
            "nomove" => {
                let hours = if self.eat(&TokenKind::LParen) {
                    let value = self.expect_nonneg_u32("expected hours inside `nomove(...)`")?;
                    self.expect(&TokenKind::RParen, "expected `)` after `nomove(...)`");
                    value
                } else {
                    self.eat(&TokenKind::Eq);
                    self.expect_nonneg_u32("expected hours after `nomove`")?
                };
                Some(Effect::NoMove(hours))
            }
            "loyalty" => {
                self.expect(&TokenKind::LParen, "expected `(` after `loyalty`");
                let npc = self.expect_ident("expected NPC identifier inside `loyalty(...)`")?;
                self.expect(&TokenKind::RParen, "expected `)` after NPC identifier");
                let delta = self.parse_signed_delta()?;
                Some(Effect::Loyalty { npc, delta, line })
            }
            "join" => {
                self.expect(&TokenKind::LParen, "expected `(` after `join`");
                let first =
                    self.expect_ident_or_string("expected ship design name inside `join(...)`")?;
                let npc = if self.eat(&TokenKind::Comma) {
                    Some(self.expect_ident(
                        "expected NPC identifier as second argument to `join(...)`",
                    )?)
                } else {
                    None
                };
                self.expect(&TokenKind::RParen, "expected `)` after `join(...)`");
                Some(Effect::JoinShip {
                    design: first,
                    npc,
                    line,
                })
            }
            "leave" => {
                self.expect(&TokenKind::LParen, "expected `(` after `leave`");
                let npc = self.expect_ident("expected NPC identifier inside `leave(...)`")?;
                self.expect(&TokenKind::RParen, "expected `)` after NPC identifier");
                Some(Effect::LeaveNpc { npc, line })
            }
            "raw" => {
                self.expect(&TokenKind::LParen, "expected `(` after `raw`");
                let token = self.expect_string("expected string literal inside `raw(\"...\")`")?;
                self.expect(&TokenKind::RParen, "expected `)` after `raw(...)`");
                Some(Effect::Raw(token))
            }
            other => {
                self.error(line, "parse-effect", format!("unknown effect `{other}`"));
                None
            }
        }
    }

    fn parse_signed_delta(&mut self) -> Option<i32> {
        if self.eat(&TokenKind::PlusEq) {
            return self.expect_int("expected integer after `+=`");
        }
        if self.eat(&TokenKind::MinusEq) {
            return self
                .expect_int("expected integer after `-=`")
                .map(|value| -value);
        }
        if self.eat(&TokenKind::Eq) {
            return self.expect_int("expected integer after `=`");
        }
        let token = self.peek().clone();
        self.error(
            token.line,
            "parse-delta",
            format!(
                "expected `+=`, `-=`, or `=`, found {}",
                describe(&token.kind)
            ),
        );
        None
    }

    fn parse_target(&mut self) -> Option<Target> {
        let token = self.peek().clone();
        match &token.kind {
            TokenKind::Label(name) => {
                let name = name.clone();
                self.advance();
                Some(Target::Label {
                    name,
                    line: token.line,
                })
            }
            TokenKind::Ident(word) if word == "stop" => {
                self.advance();
                Some(Target::Stop { line: token.line })
            }
            TokenKind::Ident(word) if word == "exit" => {
                self.advance();
                Some(Target::Exit { line: token.line })
            }
            TokenKind::Ident(word) if word == "external" => {
                self.advance();
                self.expect(&TokenKind::LParen, "expected `(` after `external`");
                let key =
                    self.expect_ident_or_string("expected dialogue key inside `external(...)`")?;
                self.expect(&TokenKind::RParen, "expected `)` after `external(...)`");
                Some(Target::External {
                    key,
                    line: token.line,
                })
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.advance();
                Some(Target::Label {
                    name,
                    line: token.line,
                })
            }
            _ => {
                self.error(
                    token.line,
                    "parse-target",
                    format!(
                        "expected `@label`, `stop`, `exit`, or `external(\"KEY\")`, found {}",
                        describe(&token.kind)
                    ),
                );
                None
            }
        }
    }

    fn parse_text_ref(&mut self) -> Option<TextRef> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::LocRef(key) => {
                self.advance();
                Some(TextRef::LocKey {
                    key,
                    line: token.line,
                })
            }
            TokenKind::String(text) => {
                self.advance();
                Some(TextRef::Inline {
                    text,
                    line: token.line,
                })
            }
            other => {
                self.error(
                    token.line,
                    "parse-text",
                    format!(
                        "expected `$loc.key` or string literal, found {}",
                        describe(&other)
                    ),
                );
                None
            }
        }
    }

    fn check_header_field(&self, name: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(word) if word == name)
            && matches!(
                self.tokens.get(self.cursor + 1).map(|token| &token.kind),
                Some(TokenKind::Colon)
            )
    }

    fn expect_label_name(&mut self, message: &str) -> Option<String> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::Label(name) | TokenKind::Ident(name) => {
                self.advance();
                Some(name)
            }
            other => {
                self.error(
                    token.line,
                    "parse-label",
                    format!("{message}, found {}", describe(&other)),
                );
                None
            }
        }
    }

    fn expect_ident(&mut self, message: &str) -> Option<String> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Some(name)
            }
            other => {
                self.error(
                    token.line,
                    "parse-ident",
                    format!("{message}, found {}", describe(&other)),
                );
                None
            }
        }
    }

    fn expect_string(&mut self, message: &str) -> Option<String> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::String(value) => {
                self.advance();
                Some(value)
            }
            other => {
                self.error(
                    token.line,
                    "parse-string",
                    format!("{message}, found {}", describe(&other)),
                );
                None
            }
        }
    }

    fn expect_ident_or_string(&mut self, message: &str) -> Option<String> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::Ident(value) | TokenKind::String(value) => {
                self.advance();
                Some(value)
            }
            other => {
                self.error(
                    token.line,
                    "parse-value",
                    format!("{message}, found {}", describe(&other)),
                );
                None
            }
        }
    }

    fn expect_int(&mut self, message: &str) -> Option<i32> {
        let token = self.peek().clone();
        match token.kind {
            TokenKind::Int(value) => {
                self.advance();
                Some(value)
            }
            other => {
                self.error(
                    token.line,
                    "parse-int",
                    format!("{message}, found {}", describe(&other)),
                );
                None
            }
        }
    }

    fn expect_nonneg_u32(&mut self, message: &str) -> Option<u32> {
        let line = self.peek().line;
        let value = self.expect_int(message)?;
        if value < 0 {
            self.error(line, "parse-negative", format!("{message}, got {value}"));
            return None;
        }
        Some(value as u32)
    }

    fn expect(&mut self, expected: &TokenKind, message: &str) -> bool {
        if self.check(expected) {
            self.advance();
            true
        } else {
            let token = self.peek().clone();
            self.error(
                token.line,
                "parse-expect",
                format!("{message}, found {}", describe(&token.kind)),
            );
            false
        }
    }

    fn eat(&mut self, expected: &TokenKind) -> bool {
        if self.check(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn eat_ident(&mut self, word: &str) -> bool {
        if self.at_ident(word) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn at_ident(&self, word: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(candidate) if candidate == word)
    }

    fn check(&self, expected: &TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(expected)
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.cursor]
    }

    fn prev_line(&self) -> usize {
        self.tokens[self.cursor.saturating_sub(1)].line
    }

    fn advance(&mut self) {
        if self.cursor + 1 < self.tokens.len() {
            self.cursor += 1;
        }
    }

    fn sync_item(&mut self) {
        self.advance();
        let mut depth = 0usize;
        while !self.at_eof() {
            match &self.peek().kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                TokenKind::Label(_) | TokenKind::Arrow if depth == 0 => break,
                TokenKind::Ident(word)
                    if depth == 0
                        && matches!(
                            word.as_str(),
                            "card" | "say" | "narrate" | "choice" | "do"
                        ) =>
                {
                    break;
                }
                _ => {}
            }
            self.advance();
        }
    }

    fn sync_to_brace(&mut self) {
        while !self.at_eof() && !self.check(&TokenKind::LBrace) && !self.check(&TokenKind::RBrace) {
            self.advance();
        }
    }

    fn error(&mut self, line: usize, code: &'static str, message: impl Into<String>) {
        self.diagnostics.error(code, self.path, Some(line), message);
    }

    fn warning(&mut self, line: usize, code: &'static str, message: impl Into<String>) {
        self.diagnostics
            .warning(code, self.path, Some(line), message);
    }
}

fn describe(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Ident(name) => format!("`{name}`"),
        TokenKind::LocRef(key) => format!("`${key}`"),
        TokenKind::Label(name) => format!("`@{name}`"),
        TokenKind::String(_) => "string literal".to_string(),
        TokenKind::Int(value) => format!("`{value}`"),
        TokenKind::LBrace => "`{`".to_string(),
        TokenKind::RBrace => "`}`".to_string(),
        TokenKind::LBracket => "`[`".to_string(),
        TokenKind::RBracket => "`]`".to_string(),
        TokenKind::LParen => "`(`".to_string(),
        TokenKind::RParen => "`)`".to_string(),
        TokenKind::Colon => "`:`".to_string(),
        TokenKind::Semi => "`;`".to_string(),
        TokenKind::Comma => "`,`".to_string(),
        TokenKind::Eq => "`=`".to_string(),
        TokenKind::Ge => "`>=`".to_string(),
        TokenKind::Percent => "`%`".to_string(),
        TokenKind::PlusEq => "`+=`".to_string(),
        TokenKind::MinusEq => "`-=`".to_string(),
        TokenKind::SlashEq => "`/=`".to_string(),
        TokenKind::Arrow => "`->`".to_string(),
        TokenKind::Eof => "end of file".to_string(),
    }
}
