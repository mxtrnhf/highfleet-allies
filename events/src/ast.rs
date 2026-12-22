use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct FileAst {
    pub path: PathBuf,
    pub namespace: Option<String>,
    pub events: Vec<EventDef>,
}

#[derive(Debug, Clone)]
pub struct EventDef {
    pub name: String,
    pub line: usize,
    pub trigger: Option<String>,
    pub weight: Option<u32>,
    pub max_fires: Option<u32>,
    pub cooldown_days: Option<u32>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Label {
        name: String,
        line: usize,
        items: Vec<Item>,
    },
    Card {
        line: usize,
        title: TextRef,
        image: String,
        music: Option<String>,
        sound: Option<String>,
        body: TextRef,
    },
    Say {
        line: usize,
        speaker: Option<String>,
        side: Option<Side>,
        attrs: PresentationAttrs,
        body: TextRef,
    },
    Choice {
        line: usize,
        label: TextRef,
        precheck: Option<TraitCheck>,
        check: Option<CheckedTrait>,
        dice: Option<DiceRoll>,
        effects: Vec<Effect>,
        target: Target,
    },
    Do {
        line: usize,
        effects: Vec<Effect>,
    },
    Jump {
        line: usize,
        target: Target,
    },
}

#[derive(Debug, Clone)]
pub struct PresentationAttrs {
    pub background: Option<String>,
    pub background_off: bool,
    pub music: Option<String>,
    pub sound: Option<String>,
    pub ambient: Option<String>,
    pub illustration: Option<String>,
    pub sprite_add: Option<String>,
    pub salute: bool,
    pub approve: bool,
    pub nospeak: bool,
    pub shadow: Option<i32>,
    pub fadeaway: Option<i32>,
    pub nobottom: bool,
}

impl Default for PresentationAttrs {
    fn default() -> Self {
        Self {
            background: None,
            background_off: false,
            music: None,
            sound: None,
            ambient: None,
            illustration: None,
            sprite_add: None,
            salute: false,
            approve: false,
            nospeak: false,
            shadow: None,
            fadeaway: None,
            nobottom: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Center,
    Right,
}

impl Side {
    pub fn as_tag_value(self) -> i32 {
        match self {
            Self::Left => 1,
            Self::Center => 0,
            Self::Right => -1,
        }
    }
}

#[derive(Debug, Clone)]
pub enum TextRef {
    LocKey { key: String, line: usize },
    Inline { text: String, line: usize },
}

impl TextRef {
    pub fn line(&self) -> usize {
        match self {
            Self::LocKey { line, .. } | Self::Inline { line, .. } => *line,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trait {
    Fear,
    Romani,
    Gerat,
    Faith,
    Right,
    Force,
    Wealth,
    Kindness,
}

impl Trait {
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "fear" => Some(Self::Fear),
            "romani" => Some(Self::Romani),
            "gerat" => Some(Self::Gerat),
            "faith" => Some(Self::Faith),
            "right" | "order" => Some(Self::Right),
            "force" => Some(Self::Force),
            "wealth" => Some(Self::Wealth),
            "kindness" => Some(Self::Kindness),
            _ => None,
        }
    }

    pub fn tag_name(self) -> &'static str {
        match self {
            Self::Fear => "FEAR",
            Self::Romani => "ROMANI",
            Self::Gerat => "GERAT",
            Self::Faith => "FAITH",
            Self::Right => "RIGHT",
            Self::Force => "FORCE",
            Self::Wealth => "WEALTH",
            Self::Kindness => "KINDNESS",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TraitCheck {
    pub trait_kind: Trait,
    pub threshold: i32,
}

#[derive(Debug, Clone)]
pub struct DiceRoll {
    pub chance: u8,
    pub on_fail: String,
    pub line: usize,
}

/// `test: trait.force = 2 on_fail -> @routed`
///
/// Unlike `require:`, a `test:` choice is always offered. When the trait threshold is not met,
/// the game looks up `<target>_FAIL` instead of `<target>`.
#[derive(Debug, Clone)]
pub struct CheckedTrait {
    pub check: TraitCheck,
    pub on_fail: String,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub enum Target {
    Label { name: String, line: usize },
    Stop { line: usize },
    Exit { line: usize },
    External { key: String, line: usize },
}

#[derive(Debug, Clone)]
pub enum Effect {
    Gold(i32),
    Moral(i32),
    Crew(i32),
    Fuel(i32),
    FuelAll,
    Intel(i32),
    NoMove(u32),
    NoRefuel,
    NoRepair,
    NoRest,
    NoShipworks,
    NoSupplies,
    Banner {
        loc_key: String,
        line: usize,
    },
    ContinueNativeEvent,
    CityFuel(u32),
    CityAmmoSet(u32),
    CityAmmoDivide(u32),
    CityRepairScale(u32),
    FleetParts(i32),
    AmmoGift {
        label: String,
        count: u32,
        line: usize,
    },
    Wound(u32),
    TreasonHigh,
    TraitDelta {
        trait_kind: Trait,
        delta: i32,
    },
    TraitLevel {
        trait_kind: Trait,
        delta: i32,
    },
    Loyalty {
        npc: String,
        delta: i32,
        line: usize,
    },
    JoinShip {
        design: String,
        npc: Option<String>,
        line: usize,
    },
    LeaveNpc {
        npc: String,
        line: usize,
    },
    SetTrigger {
        name: String,
        value: i32,
    },
    AddTrigger {
        name: String,
        delta: i32,
    },
    Raw(String),
}
