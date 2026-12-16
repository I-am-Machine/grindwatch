use crate::bar::BarCalib;
use crate::exptable::{default_base_table, ExpTable};
use crate::parser::ParserConfig;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct CharacterConfig {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    pub level: u32,
    pub chat: Option<Region>,
    pub bar: Option<Region>,
    pub bar_calib: Option<BarCalib>,
    pub auto: bool,
    pub level_region: Option<Region>,
    pub name_region: Option<Region>,
    pub name_auto: bool,
}

impl Default for CharacterConfig {
    fn default() -> Self {
        Self {
            id: 1,
            name: "Assassin Cross".into(),
            enabled: true,
            level: 50,
            chat: None,
            bar: None,
            bar_calib: None,
            auto: true,
            level_region: None,
            name_region: None,
            name_auto: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct OcrConfig {
    pub scale: u32,
    pub invert: bool,
    pub language: String,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self { scale: 3, invert: true, language: "auto".into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    pub characters: Vec<CharacterConfig>,
    pub poll_ms: u64,
    pub idle_pause_secs: u64,
    pub tolerance_pct: f64,
    pub ocr: OcrConfig,
    pub parser: ParserConfig,
    pub base_exp_table: ExpTable,
    pub autostart: bool,
    pub start_menu: bool,
    pub always_on_top: bool,
    pub save_debug_frames: bool,
    pub hunt_enabled: bool,
    pub hunt_min_alarm_secs: u64,
    pub hunt_flash: bool,
    pub hunt_sound: bool,
    pub compact: bool,
    /// Weight share (in %) at which the inventory counts as full, as set for autohunt in the game.
    /// The player sets 68 there on purpose: above 70 % the game stops HP and SP regeneration, and
    /// a heavy find must not take a character over it (it would die). Never changed by the
    /// tracker on its own.
    pub weight_full_pct: f64,
    /// From this weight share (in %) the full warning (alert) comes.
    pub weight_warn_pct: f64,
    /// Weight share from which the app shows the weight red, and yellow.
    #[serde(default = "default_weight_red")]
    pub weight_red_pct: f64,
    #[serde(default = "default_weight_yellow")]
    pub weight_yellow_pct: f64,
    /// Telegram notifications (bot token, chat, what to send).
    pub telegram: TelegramConfig,
    /// Market prices from player stores: sharing them, the server (see `market`).
    pub market: MarketConfig,
    /// New versions are installed without the click, while no store is open (see
    /// `update::Updater::auto`). Off until the player turns it on. Not `auto_update`: 1.3.103
    /// had that on by default and wrote it so into every file it saved, so a `true` there was no
    /// choice of the player's; it is left unread.
    pub auto_install: bool,
    /// Every Ragnarok client at high priority, through a helper with administrator rights (switch
    /// „Spiel-Prio“, see `win::gameprio`). Off until the player turns it on: Windows asks for
    /// administrator rights then.
    pub game_priority: bool,
    /// Language of the tracker's texts: "de", "en", "fr", "es", or "auto" for the language of
    /// Windows (see `i18n::resolve`).
    pub ui_language: String,
    /// Todes-Clips: the tracker records every game window and keeps the last 15 seconds before a
    /// death of the dead character's window as a clip (see `deathclip`). Off until the player
    /// turns it on (the skull at the top).
    pub death_clips: bool,
    /// Seconds before the death a death clip holds (set on its page).
    pub death_clip_secs: u32,
    /// WoE-Clips: a clip when one of the characters knocks a player down, for it and the ones that
    /// hit that player shortly before (see `deathclip`). Off until the player turns it on (the
    /// castle with "WoE" at the top).
    pub woe_clips: bool,
    /// Seconds before the kill a WoE clip holds.
    pub woe_clip_secs: u32,
    /// WoE-Ton: a short sound as soon as another character comes into the picture of a game
    /// window on a WoE map, told by its guild emblem (see `woesound`). Off until the player turns
    /// it on (the castle with "WoE" at the top).
    pub woe_sound: bool,
    /// ... only for characters of other guilds than the own one.
    pub woe_sound_others: bool,
    /// MVP-Timer: the tracker reads the MVP announcements and the game's boss alarm in the chat
    /// (see `mvp`). On unless the player turns it off (the MVP sign at the top).
    pub mvp_timer: bool,
    /// A sound (and a line in the tracker) when one of the characters fights a mini boss (see
    /// `miniboss`). Off unless the player turns it on (the MVP sign at the top).
    pub miniboss_sound: bool,
    /// The marks of mini bosses left alive also as a ring on the game's minimap (see
    /// `bossmarks`). On unless the player turns it off (the MVP sign at the top).
    pub miniboss_overlay: bool,
    /// The channel the /navi commands of the mini boss marks are for (see `bossmarks::channel`):
    /// "a" to "z", empty for the original map.
    pub navi_channel: String,
    /// Characters whose EXP/h comes from the steps of the Base bar (or of the share in the small
    /// character window) instead of their battle log: a click on their EXP/h (see
    /// `barsteps::by_bar`). For hunts that kill many monsters at once.
    pub exp_from_bar: Vec<String>,
}

/// Market prices read in player stores (see `market`). The keys are like passwords: they stay in
/// this file and never go into logs or error texts (hence no derived `Debug`).
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct MarketConfig {
    /// Prices read in player stores go to the market server. Always on: earlier versions could
    /// switch it off, the market thread turns it on again (see `market::Worker`).
    pub share: bool,
    /// The market server prices go to and the "Markt" page asks (empty: none yet). The
    /// environment variable `GRINDWATCH_MARKET_URL` takes precedence.
    pub server_url: String,
    /// Key the market server wants with uploads (empty: none).
    pub upload_key: String,
    /// Random id of this installation, for the server's rate limits. No personal data.
    pub install_id: String,
    /// Game server or region sent with every price; store windows do not show it, so it is set
    /// here when prices of different servers must not mix (empty: none).
    pub region: String,
    /// The market server runs inside this tracker (on the PC that collects for everyone).
    pub server_on: bool,
    /// Address and port it listens on; 127.0.0.1 keeps it to this PC (a tunnel forwards to it).
    pub server_bind: String,
    /// Key uploads must carry (empty: none).
    pub server_key: String,
    /// The map values of the characters (loot, weight, EXP and kills per map) go to the market
    /// server, without names (see `mapshare`). On unless the player turns it off.
    pub share_maps: bool,
    /// Secret the characters' keys are made with; never leaves this PC.
    pub map_secret: String,
    /// What helps find faults goes to the market server: pictures of the game (`diagreport`),
    /// the tracker's logs (`logreport`), reports of unread names, maps, loot and stores
    /// (`namereport`, `marketreport`) and the records of the market reading (`marketrec`). On
    /// unless the player turns it off; off, none of it is made or sent.
    pub diagnostics: bool,
}

impl Default for MarketConfig {
    fn default() -> Self {
        Self {
            share: true,
            server_url: String::new(),
            upload_key: String::new(),
            install_id: String::new(),
            region: String::new(),
            server_on: false,
            server_bind: crate::market::DEFAULT_BIND.into(),
            server_key: String::new(),
            share_maps: true,
            map_secret: String::new(),
            diagnostics: true,
        }
    }
}

impl std::fmt::Debug for MarketConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set = |k: &str| if k.is_empty() { "" } else { "<gesetzt>" };
        f.debug_struct("MarketConfig")
            .field("share", &self.share)
            .field("server_url", &self.server_url)
            .field("upload_key", &set(&self.upload_key))
            .field("region", &self.region)
            .field("server_on", &self.server_on)
            .field("server_bind", &self.server_bind)
            .field("server_key", &set(&self.server_key))
            .field("share_maps", &self.share_maps)
            .field("map_secret", &set(&self.map_secret))
            .field("diagnostics", &self.diagnostics)
            .finish()
    }
}

/// The rules the potion lists are learnt with. 2: only clear and consistent rises of a bar make
/// an item a potion, known ones too (see `pots::classify`); the lists learnt with the lax rules
/// before held Fly Wings and found Blue Herbs, so they are learnt anew once (see
/// `TelegramConfig::migrate_pot_rules`).
pub const POT_RULES: u8 = 2;

/// Telegram notifications. The token is like a password: it stays in this file on this PC and
/// never goes into logs or error texts (hence no derived `Debug`).
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct TelegramConfig {
    pub token: String,
    /// The private chat the messages go to (taken from the newest message to the bot).
    pub chat_id: Option<i64>,
    /// The bot's name and username, and the first name of the chat partner, for the status.
    pub bot_name: String,
    pub bot_username: String,
    pub chat_name: String,
    /// "Status" (or /status) to the bot from that chat brings a picture of the compact overview
    /// of all characters back. On by default (files of earlier versions lack the key and get it
    /// on); the tracker then asks Telegram for new messages to the bot all the time.
    pub status_cmd: bool,
    /// WhatsApp through CallMeBot: the player's own number ("+49…") and the key CallMeBot sent.
    /// The key is like a password (never in logs). Both set: messages go there too.
    pub wa_phone: String,
    pub wa_key: String,
    /// The game overlay (header button). Kept here with the other window settings, since this
    /// part of the file is what the window saves.
    pub overlay: OverlayConfig,
    /// The two weight warnings: on/off (the names stay from the first version) and their shares
    /// in %.
    pub weight_55: bool,
    pub weight_66: bool,
    pub weight_low_pct: u8,
    pub weight_high_pct: u8,
    pub dead_or_stopped: bool,
    pub card: bool,
    /// Items (by their name in the game) that send a message when a character picks one up while
    /// farming, chosen from the items found so far. A card in it goes out even with `card` off.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items_msg: Vec<String>,
    /// No EXP and no Zeny for 5 minutes after a long steady run.
    pub no_progress: bool,
    /// The storage plan (when to empty which inventories) shows in the overview.
    pub plan_show: bool,
    /// The storage plan by Telegram: a message when the next run is due, a last reminder before
    /// its deadline, and the day's plan once in the morning. On by default, next to the weight
    /// warnings (files of earlier versions lack the key and get it on).
    pub plan_msg: bool,
    /// Night rest for the storage plan: no run in it. Bedtime in minutes after midnight, and
    /// hours of sleep.
    pub sleep_on: bool,
    pub sleep_start_min: u32,
    pub sleep_hours: f64,
    /// No storage run during the War of Emperium (official times; SEA instead of EU).
    pub woe_on: bool,
    pub woe_sea: bool,
    /// A regular time away from the PC (work, out): no storage run in it. Local minutes after
    /// midnight, weekdays as bits (bit 0 = Monday).
    pub away_on: bool,
    pub away_start_min: u32,
    pub away_end_min: u32,
    pub away_days: u8,
    /// Characters the player marked as having the Gym Pass already (no hint about it).
    pub gym_pass: Vec<String>,
    /// Characters the player marked as not looting (switch in the overview): no hints about
    /// missing item messages or a closed inventory, no inventory forecast, no storage run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub no_loot: Vec<String>,
    /// Characters in the leech mode (switch "Leech" in the overview, see `leech`): an alarm
    /// when a monster attacks one, also when it misses, and when one is no longer hidden.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub leech: Vec<String>,
    /// Earlier versions counted SP potions only for the characters listed here; now every
    /// character's potions are counted. Kept so old files load.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sp_pots: Vec<String>,
    /// Per character the items that are its SP potions and its heal potions (icon signatures,
    /// see `pots`; found by what the autopot drinks, or added by the player), and the items the
    /// player took out of them (never added again by themselves).
    pub sp_pot_items: std::collections::BTreeMap<String, Vec<String>>,
    pub sp_pot_removed: std::collections::BTreeMap<String, Vec<String>>,
    pub hp_pot_items: std::collections::BTreeMap<String, Vec<String>>,
    pub hp_pot_removed: std::collections::BTreeMap<String, Vec<String>>,
    /// Pots mode per character, set by the player (in its view, or with the switch in the
    /// overview): on or off. A character not listed is
    /// automatic: on once one of its autopot's potions is known (see `pots_active`).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pots_mode: std::collections::BTreeMap<String, bool>,
    /// What the "Map gesamt" line of a character's row shows, chosen by the player (a click on
    /// "Map gesamt"). A character not listed shows its kills and the loot's Zeny.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub map_total: std::collections::BTreeMap<String, MapTotalShow>,
    /// The rules the potion lists were learnt with (see `POT_RULES`). A file without it was
    /// written before this version: 0.
    #[serde(default)]
    pub pot_rules: u8,
    /// Per character the elemental converters its autohunt uses (element keys, see
    /// `pots::Element`; found when one is used up while hunting), and the ones the player took
    /// out of them.
    pub conv_items: std::collections::BTreeMap<String, Vec<String>>,
    pub conv_removed: std::collections::BTreeMap<String, Vec<String>>,
    /// Earlier versions knew one SP potion per character: read once and moved into
    /// `sp_pot_items` by `AppConfig::load`, no longer written.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sp_pot_item: std::collections::BTreeMap<String, String>,
    /// A message when a character's SP or heal potions or its converters last less than an hour,
    /// and when they are gone.
    pub pots_msg: bool,
    /// A message when a hunting character's inventory stays closed or off the potion tab.
    pub inv_msg: bool,
    /// A message when the game announces an MVP (`mvp`). Off unless switched on: not every
    /// player hunts MVPs.
    pub mvp_msg: bool,
    /// A reminder five minutes before an MVP is due (`mvp`). Off unless switched on.
    pub mvp_remind: bool,
    /// A message when one of the characters meets a mini boss (`miniboss`), for all characters.
    /// Off unless switched on (the MVP page, beside the sound).
    pub miniboss_msg: bool,
    /// A message when one of the characters finds the card of a mini boss (`miniboss::CARDS`),
    /// also while the card messages (`card`) are off. Off unless switched on (the MVP page).
    pub miniboss_card_msg: bool,
    /// The taskbar button blinks at a warning until the window is brought up.
    pub flash_taskbar: bool,
    /// Characters without messages; every other character gets them, new ones too.
    pub muted: Vec<String>,
}

impl Default for TelegramConfig {
    fn default() -> Self {
        Self {
            token: String::new(),
            chat_id: None,
            bot_name: String::new(),
            bot_username: String::new(),
            chat_name: String::new(),
            status_cmd: true,
            wa_phone: String::new(),
            wa_key: String::new(),
            overlay: OverlayConfig::default(),
            weight_55: true,
            weight_66: true,
            weight_low_pct: crate::notify::WEIGHT_STEPS[0],
            weight_high_pct: crate::notify::WEIGHT_STEPS[1],
            dead_or_stopped: true,
            card: true,
            items_msg: Vec::new(),
            no_progress: true,
            plan_show: true,
            plan_msg: true,
            sleep_on: true,
            sleep_start_min: 23 * 60 + 30,
            sleep_hours: 9.0,
            woe_on: true,
            away_on: false,
            away_start_min: 8 * 60,
            away_end_min: 17 * 60,
            away_days: 0b001_1111,
            gym_pass: Vec::new(),
            no_loot: Vec::new(),
            leech: Vec::new(),
            sp_pots: Vec::new(),
            pots_msg: true,
            inv_msg: true,
            mvp_msg: false,
            mvp_remind: false,
            miniboss_msg: false,
            miniboss_card_msg: false,
            flash_taskbar: true,
            sp_pot_items: std::collections::BTreeMap::new(),
            sp_pot_removed: std::collections::BTreeMap::new(),
            hp_pot_items: std::collections::BTreeMap::new(),
            hp_pot_removed: std::collections::BTreeMap::new(),
            pots_mode: std::collections::BTreeMap::new(),
            map_total: std::collections::BTreeMap::new(),
            pot_rules: POT_RULES,
            conv_items: std::collections::BTreeMap::new(),
            conv_removed: std::collections::BTreeMap::new(),
            sp_pot_item: std::collections::BTreeMap::new(),
            woe_sea: false,
            muted: Vec::new(),
        }
    }
}

/// The same item name, by its letters and digits only, case aside ("Jeniffer Card." is
/// "Jeniffer Card").
pub fn same_item(a: &str, b: &str) -> bool {
    let k = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let (ka, kb) = (k(a), k(b));
    !ka.is_empty() && ka == kb
}

/// Whether `item` is in the list of chosen items.
pub fn item_listed(list: &[String], item: &str) -> bool {
    list.iter().any(|i| same_item(i, item))
}

/// What the "Map gesamt" line of a character's row shows: its kills on the map, the loot's Zeny,
/// its damage per second there, and how many of the chosen items it picked up there (e.g.
/// "1.234 Witch Starsand"). Without a choice: kills, Zeny and DPS; a choice saved before the DPS
/// came (1.3.318) shows it too.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct MapTotalShow {
    pub kills: bool,
    pub zeny: bool,
    pub dps: bool,
    /// Items by their name in the game, in the order the player ticked them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
}

impl Default for MapTotalShow {
    fn default() -> Self {
        MapTotalShow { kills: true, zeny: true, dps: true, items: Vec::new() }
    }
}

impl MapTotalShow {
    /// The item ticked on or off: on goes to the end of the line, off leaves it.
    pub fn toggle_item(&mut self, item: &str) {
        if let Some(i) = self.items.iter().position(|x| x == item) {
            self.items.remove(i);
        } else {
            self.items.push(item.to_string());
        }
    }
}

/// The game overlay: small windows of the tracker's own above the game clients.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct OverlayConfig {
    pub on: bool,
    /// A small panel on every game window, following it. Files of earlier versions, which only
    /// knew the overview, load with it on: the player asked for the overlay on every client.
    pub per_client: bool,
    /// The overview of all characters in one window of its own (the first kind of overlay).
    pub overview: bool,
    /// Where the panel sits inside each game window.
    pub anchor: OverlayAnchor,
    /// Clicks go through the overview into the game below it; off to move it. The panels on the
    /// game windows always let clicks through.
    pub click_through: bool,
    /// Opacity in % (40 to 100).
    pub opacity_pct: u8,
    /// Only characters that have a problem right now.
    pub only_warnings: bool,
    /// Top left corner of the overview on the desktop in points, once moved.
    pub pos: Option<[f32; 2]>,
    /// Folded away with the small button beside it: the panels and the overview are hidden, only
    /// their small buttons stay, to show them again.
    pub hidden: bool,
    /// Where the panels were dragged to, the same in every game window: their top left corner in
    /// screen pixels from the top left of the window's client area (the game's HUD has a fixed
    /// size in pixels). None: the place of `anchor`.
    pub offset: Option<[i32; 2]>,
    /// The panels on the game windows as one line (EXP/h, weight, potions, the first warning)
    /// instead of the detailed card.
    pub compact: bool,
    /// What the panels on the game windows show.
    pub fields: OverlayFields,
}

/// What the panels on the game windows show, each switched on and off by itself. Files of
/// earlier versions load with everything on.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct OverlayFields {
    pub exp: bool,
    /// EXP/h of the last 5 minutes, beside the 15 minutes of `exp`.
    pub exp_short: bool,
    pub level_up: bool,
    /// The time to the next job level. Off at first: it widens the card, and files of earlier
    /// versions keep their panels as they were.
    pub job_up: bool,
    pub zeny: bool,
    pub kills: bool,
    /// Damage per second of the last 5 minutes (see `dps`). Off at first, like `job_up`: it
    /// widens the card.
    pub dps: bool,
    /// The character's next storage run.
    pub run: bool,
    /// SP and heal potions and the converters the autohunt uses.
    pub pots: bool,
    pub warnings: bool,
}

impl Default for OverlayFields {
    fn default() -> Self {
        Self { exp: true, exp_short: true, level_up: true, job_up: false, zeny: true, kills: true, dps: false, run: true, pots: true, warnings: true }
    }
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            on: false,
            per_client: true,
            overview: false,
            anchor: OverlayAnchor::default(),
            click_through: true,
            opacity_pct: 90,
            only_warnings: false,
            pos: None,
            hidden: false,
            offset: None,
            compact: false,
            fields: OverlayFields::default(),
        }
    }
}

/// Where the per-window panel sits in a game window. Saved as a word; a word this version does
/// not know (written by a later one) loads as the default instead of failing the whole file.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(from = "String", into = "String")]
pub enum OverlayAnchor {
    /// Top centre: the game draws no HUD there.
    #[default]
    TopCenter,
    /// Bottom centre, just above the EXP bars.
    BottomCenter,
    /// Top right, below the minimap and the map name.
    TopRight,
}

impl OverlayAnchor {
    pub const ALL: [OverlayAnchor; 3] = [OverlayAnchor::TopCenter, OverlayAnchor::BottomCenter, OverlayAnchor::TopRight];

    /// The place as shown in the window, in the player's language (saved is the word of
    /// `From<OverlayAnchor> for String`).
    pub fn label(self) -> &'static str {
        use crate::tr;
        match self {
            OverlayAnchor::TopCenter => tr!("oben Mitte"),
            OverlayAnchor::BottomCenter => tr!("unten Mitte"),
            OverlayAnchor::TopRight => tr!("oben rechts unter der Minimap"),
        }
    }
}

impl From<String> for OverlayAnchor {
    fn from(s: String) -> Self {
        match s.as_str() {
            "bottom_center" => OverlayAnchor::BottomCenter,
            "top_right" => OverlayAnchor::TopRight,
            _ => OverlayAnchor::TopCenter,
        }
    }
}

impl From<OverlayAnchor> for String {
    fn from(a: OverlayAnchor) -> Self {
        match a {
            OverlayAnchor::TopCenter => "top_center",
            OverlayAnchor::BottomCenter => "bottom_center",
            OverlayAnchor::TopRight => "top_right",
        }
        .to_string()
    }
}

impl std::fmt::Debug for TelegramConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramConfig")
            .field("token", &if self.token.is_empty() { "" } else { "<gesetzt>" })
            .field("chat_id", &self.chat_id.map(|_| "<gesetzt>"))
            .field("bot_username", &self.bot_username)
            .field("wa_phone", &if self.wa_phone.is_empty() { "" } else { "<gesetzt>" })
            .field("wa_key", &if self.wa_key.is_empty() { "" } else { "<gesetzt>" })
            .field("weight_55", &self.weight_55)
            .field("weight_66", &self.weight_66)
            .field("weight_low_pct", &self.weight_low_pct)
            .field("weight_high_pct", &self.weight_high_pct)
            .field("dead_or_stopped", &self.dead_or_stopped)
            .field("card", &self.card)
            .field("items_msg", &self.items_msg)
            .field("no_progress", &self.no_progress)
            .field("plan_show", &self.plan_show)
            .field("plan_msg", &self.plan_msg)
            .field("sleep_on", &self.sleep_on)
            .field("sleep_start_min", &self.sleep_start_min)
            .field("sleep_hours", &self.sleep_hours)
            .field("woe_on", &self.woe_on)
            .field("woe_sea", &self.woe_sea)
            .field("muted", &self.muted)
            .finish()
    }
}

impl TelegramConfig {
    /// A token and a chat to write to.
    pub fn connected(&self) -> bool {
        !self.token.is_empty() && self.chat_id.is_some()
    }

    /// A WhatsApp number and its CallMeBot key.
    pub fn wa_connected(&self) -> bool {
        !self.wa_phone.is_empty() && !self.wa_key.is_empty()
    }

    /// Telegram or WhatsApp is set up: messages have somewhere to go.
    pub fn any_channel(&self) -> bool {
        self.connected() || self.wa_connected()
    }

    pub fn wants(&self, c: crate::notify::Category) -> bool {
        use crate::notify::Category::*;
        match c {
            Weight55 => self.weight_55,
            Weight66 => self.weight_66,
            DeadOrStopped => self.dead_or_stopped,
            Card => self.card,
            Item => !self.items_msg.is_empty(),
            NoProgress => self.no_progress,
            Plan => self.plan_msg,
            Pots => self.pots_msg,
            Inventory => self.inv_msg,
            // Announcements and reminders have a switch each (the engine asks the right one).
            Mvp => self.mvp_msg || self.mvp_remind,
            Miniboss => self.miniboss_msg,
        }
    }

    /// Whether this message goes out by its kind: a card also with the card switch off when it
    /// is one of the chosen items or a mini boss's card with that switch on
    /// (`miniboss_card_msg`), a chosen item only while it is still chosen.
    pub fn wants_note(&self, note: &crate::notify::Note) -> bool {
        use crate::notify::Category::*;
        let chosen = note.item.as_deref().is_some_and(|i| self.wants_item(i));
        let boss_card = self.miniboss_card_msg && note.item.as_deref().and_then(crate::miniboss::card_of).is_some();
        match note.category {
            Card => self.card || chosen || boss_card,
            Item => chosen,
            c => self.wants(c),
        }
    }

    /// Whether picking up this item sends a message (see `items_msg`).
    pub fn wants_item(&self, item: &str) -> bool {
        item_listed(&self.items_msg, item)
    }

    /// The item ticked on or off for messages.
    pub fn toggle_item_msg(&mut self, item: &str) {
        let before = self.items_msg.len();
        self.items_msg.retain(|i| !same_item(i, item));
        if self.items_msg.len() == before {
            self.items_msg.push(item.trim().to_string());
        }
    }

    /// The time away from the PC, if set.
    pub fn away(&self) -> Option<crate::storageplan::Away> {
        (self.away_on && self.away_days != 0 && self.away_start_min != self.away_end_min)
            .then(|| crate::storageplan::Away { start_min: self.away_start_min % 1440, end_min: self.away_end_min % 1440, days: self.away_days })
    }

    /// The night rest for the storage plan, if set.
    pub fn sleep(&self) -> Option<crate::storageplan::Sleep> {
        self.sleep_on.then(|| crate::storageplan::Sleep { start_min: self.sleep_start_min % 1440, hours: self.sleep_hours.clamp(1.0, 16.0) })
    }

    /// The two weight warnings in %, the lower first (1 to 99).
    pub fn weight_steps(&self) -> [u8; 2] {
        let (a, b) = (self.weight_low_pct.clamp(1, 99), self.weight_high_pct.clamp(1, 99));
        [a.min(b), a.max(b)]
    }

    pub fn is_muted(&self, name: &str) -> bool {
        self.muted.iter().any(|m| crate::names::same_name(m, name))
    }

    /// Whether a message of this kind about this char stays quiet. Counting SP-Pots is switched
    /// on per char, which already asks for its messages: they go out even for a muted char.
    /// (Potions are counted for every character now; the potion messages were asked for, so
    /// they still go out for a muted char.)
    pub fn silenced(&self, name: &str, c: crate::notify::Category) -> bool {
        c != crate::notify::Category::Pots && self.is_muted(name)
    }

    fn pot_lists(&self, hp: bool) -> (&std::collections::BTreeMap<String, Vec<String>>, &std::collections::BTreeMap<String, Vec<String>>) {
        if hp {
            (&self.hp_pot_items, &self.hp_pot_removed)
        } else {
            (&self.sp_pot_items, &self.sp_pot_removed)
        }
    }

    fn pot_lists_mut(&mut self, hp: bool) -> (&mut std::collections::BTreeMap<String, Vec<String>>, &mut std::collections::BTreeMap<String, Vec<String>>) {
        if hp {
            (&mut self.hp_pot_items, &mut self.hp_pot_removed)
        } else {
            (&mut self.sp_pot_items, &mut self.sp_pot_removed)
        }
    }

    /// The heal (`hp`) or SP potions of a character (signatures as hex); none while its pots
    /// mode is off.
    pub fn pot_items(&self, name: &str, hp: bool) -> &[String] {
        if self.pots_mode(name) == Some(false) {
            return &[];
        }
        self.pot_lists(hp).0.iter().find(|(k, _)| crate::names::same_name(k, name)).map_or(&[], |(_, v)| v.as_slice())
    }

    /// The heal or SP potions of a character as signatures.
    pub fn pot_sigs(&self, name: &str, hp: bool) -> Vec<crate::pots::Sig> {
        self.pot_items(name, hp).iter().filter_map(|h| crate::pots::sig_from_hex(h)).filter(|s| !crate::pots::never_a_potion(s)).collect()
    }

    /// Whether the player took the item out of the character's heal or SP potions.
    pub fn pot_removed(&self, name: &str, hp: bool, sig: &crate::pots::Sig) -> bool {
        self.pot_lists(hp).1.iter().any(|(k, v)| crate::names::same_name(k, name) && crate::pots::listed(v, sig))
    }

    fn entry<'a>(map: &'a mut std::collections::BTreeMap<String, Vec<String>>, name: &str) -> &'a mut Vec<String> {
        let key = map.keys().find(|k| crate::names::same_name(k, name)).cloned().unwrap_or_else(|| name.to_string());
        map.entry(key).or_default()
    }

    /// Counts the item as heal or SP potion of the character (from now on, also after a
    /// restart); one item is never both, and a Fly Wing neither. Returns whether it was new.
    pub fn add_pot_item(&mut self, name: &str, hp: bool, sig: &crate::pots::Sig) -> bool {
        if crate::pots::never_a_potion(sig) || self.pots_mode(name) == Some(false) {
            return false;
        }
        {
            let (other, _) = self.pot_lists_mut(!hp);
            crate::pots::unlist(Self::entry(other, name), sig);
            other.retain(|_, v| !v.is_empty());
        }
        let (items, removed) = self.pot_lists_mut(hp);
        crate::pots::unlist(Self::entry(removed, name), sig);
        removed.retain(|_, v| !v.is_empty());
        let list = Self::entry(items, name);
        let new = !crate::pots::listed(list, sig);
        if new {
            list.push(crate::pots::sig_hex(sig));
        }
        new
    }

    /// Takes the item out of the character's heal or SP potions without remembering it as taken
    /// out by the player (it was found to be loot), so it can come back if the autopot uses it.
    pub fn unlist_pot_item(&mut self, name: &str, hp: bool, sig: &crate::pots::Sig) {
        let (items, _) = self.pot_lists_mut(hp);
        crate::pots::unlist(Self::entry(items, name), sig);
        items.retain(|_, v| !v.is_empty());
    }

    /// Stops counting the item (all signatures of it) as heal or SP potion of the character.
    pub fn remove_pot_item(&mut self, name: &str, hp: bool, sig: &crate::pots::Sig) {
        let (items, removed) = self.pot_lists_mut(hp);
        crate::pots::unlist(Self::entry(items, name), sig);
        items.retain(|_, v| !v.is_empty());
        let removed = Self::entry(removed, name);
        if !crate::pots::listed(removed, sig) {
            removed.push(crate::pots::sig_hex(sig));
        }
    }

    pub fn sp_items(&self, name: &str) -> &[String] {
        self.pot_items(name, false)
    }

    pub fn sp_sigs(&self, name: &str) -> Vec<crate::pots::Sig> {
        self.pot_sigs(name, false)
    }

    pub fn sp_removed(&self, name: &str, sig: &crate::pots::Sig) -> bool {
        self.pot_removed(name, false, sig)
    }

    pub fn add_sp_item(&mut self, name: &str, sig: &crate::pots::Sig) -> bool {
        self.add_pot_item(name, false, sig)
    }

    pub fn remove_sp_item(&mut self, name: &str, sig: &crate::pots::Sig) {
        self.remove_pot_item(name, false, sig)
    }

    /// The elemental converters the character's autohunt uses.
    pub fn conv_elements(&self, name: &str) -> Vec<crate::pots::Element> {
        let list = self.conv_items.iter().find(|(k, _)| crate::names::same_name(k, name)).map_or(&[][..], |(_, v)| v.as_slice());
        list.iter().filter_map(|k| crate::pots::Element::from_key(k)).collect()
    }

    /// Whether the player took the converter out of the character's converters.
    pub fn conv_removed(&self, name: &str, e: crate::pots::Element) -> bool {
        self.conv_removed.iter().any(|(k, v)| crate::names::same_name(k, name) && v.iter().any(|x| x == e.key()))
    }

    /// Counts the converter as one the character uses (from now on, also after a restart).
    /// Returns whether it was new.
    pub fn add_conv(&mut self, name: &str, e: crate::pots::Element) -> bool {
        Self::entry(&mut self.conv_removed, name).retain(|k| k != e.key());
        self.conv_removed.retain(|_, v| !v.is_empty());
        let list = Self::entry(&mut self.conv_items, name);
        let new = !list.iter().any(|k| k == e.key());
        if new {
            list.push(e.key().to_string());
        }
        new
    }

    /// Stops counting the converter for the character; it is not added again by itself.
    pub fn remove_conv(&mut self, name: &str, e: crate::pots::Element) {
        Self::entry(&mut self.conv_items, name).retain(|k| k != e.key());
        self.conv_items.retain(|_, v| !v.is_empty());
        let removed = Self::entry(&mut self.conv_removed, name);
        if !removed.iter().any(|k| k == e.key()) {
            removed.push(e.key().to_string());
        }
    }

    /// Fly Wings and converters that earlier versions took for potions leave the lists.
    fn drop_non_potions(&mut self) {
        for map in [&mut self.sp_pot_items, &mut self.sp_pot_removed, &mut self.hp_pot_items, &mut self.hp_pot_removed] {
            for list in map.values_mut() {
                list.retain(|h| crate::pots::sig_from_hex(h).is_none_or(|s| !crate::pots::never_a_potion(&s)));
            }
            map.retain(|_, v| !v.is_empty());
        }
    }

    /// The pots mode the player set for the character: on, off, or `None` for automatic.
    pub fn pots_mode(&self, name: &str) -> Option<bool> {
        self.pots_mode.iter().find(|(k, _)| crate::names::same_name(k, name)).map(|(_, v)| *v)
    }

    pub fn set_pots_mode(&mut self, name: &str, mode: Option<bool>) {
        self.pots_mode.retain(|k, _| !crate::names::same_name(k, name));
        if let Some(on) = mode {
            self.pots_mode.insert(name.to_string(), on);
        }
    }

    /// What the character's "Map gesamt" line shows (kills and Zeny unless the player chose).
    pub fn map_total(&self, name: &str) -> MapTotalShow {
        self.map_total.iter().find(|(k, _)| crate::names::same_name(k, name)).map(|(_, v)| v.clone()).unwrap_or_default()
    }

    /// The player's choice for the line; the plain one (kills and Zeny) is not kept.
    pub fn set_map_total(&mut self, name: &str, show: MapTotalShow) {
        self.map_total.retain(|k, _| !crate::names::same_name(k, name));
        if show != MapTotalShow::default() {
            self.map_total.insert(name.to_string(), show);
        }
    }

    /// What the automatic pots mode says: on once one of the autopot's potions is known for the
    /// character (found by the bars, or added by the player).
    pub fn pots_auto(&self, name: &str) -> bool {
        !self.pot_items(name, false).is_empty() || !self.pot_items(name, true).is_empty()
    }

    /// Whether the character is in pots mode: its potions counted and shown, their messages,
    /// the hints that help to find them, and its weight without them.
    pub fn pots_active(&self, name: &str) -> bool {
        self.pots_mode(name).unwrap_or_else(|| self.pots_auto(name))
    }

    /// Lists learnt with earlier rules are learnt anew, once: the lax rules took Fly Wings that a
    /// regeneration tick met now and then, and Blue Herbs a character found, for SP potions.
    /// What the player took out stays out. Returns whether anything changed.
    pub fn migrate_pot_rules(&mut self) -> bool {
        if self.pot_rules >= POT_RULES {
            return false;
        }
        self.sp_pot_items.clear();
        self.hp_pot_items.clear();
        self.pot_rules = POT_RULES;
        true
    }

    /// Pots mode per character set from outside once: `pots-modus.json` in `dir` maps character
    /// names to true (on), false (off) or null (automatic). The file is renamed to
    /// `pots-modus.json.erledigt` afterwards. Returns whether something was set.
    pub fn apply_pots_mode_file(&mut self, dir: &Path) -> bool {
        let path = dir.join("pots-modus.json");
        let Ok(bytes) = std::fs::read(&path) else { return false };
        let Ok(modes) = serde_json::from_slice::<std::collections::BTreeMap<String, Option<bool>>>(&bytes) else { return false };
        for (name, mode) in &modes {
            self.set_pots_mode(name, *mode);
        }
        let _ = std::fs::rename(&path, dir.join("pots-modus.json.erledigt"));
        !modes.is_empty()
    }

    /// The single SP potion of earlier versions joins the character's SP potions.
    fn migrate_sp_pots(&mut self) {
        for (name, hex) in std::mem::take(&mut self.sp_pot_item) {
            let list = Self::entry(&mut self.sp_pot_items, &name);
            if !list.contains(&hex) {
                list.push(hex);
            }
        }
    }

    pub fn set_muted(&mut self, name: &str, muted: bool) {
        self.muted.retain(|m| !crate::names::same_name(m, name));
        if muted {
            self.muted.push(name.to_string());
            self.muted.sort_by_key(|m| m.to_lowercase());
        }
    }

    /// Whether the player marked the character as not looting.
    pub fn loots_nothing(&self, name: &str) -> bool {
        self.no_loot.iter().any(|m| crate::names::same_name(m, name))
    }

    pub fn set_loots_nothing(&mut self, name: &str, on: bool) {
        self.no_loot.retain(|m| !crate::names::same_name(m, name));
        if on {
            self.no_loot.push(name.to_string());
            self.no_loot.sort_by_key(|m| m.to_lowercase());
        }
    }

    /// Whether the character is in the leech mode (see `leech`).
    pub fn is_leech(&self, name: &str) -> bool {
        self.leech.iter().any(|m| crate::names::same_name(m, name))
    }

    pub fn set_leech(&mut self, name: &str, on: bool) {
        self.leech.retain(|m| !crate::names::same_name(m, name));
        if on {
            self.leech.push(name.to_string());
            self.leech.sort_by_key(|m| m.to_lowercase());
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            characters: vec![CharacterConfig::default()],
            poll_ms: 500,
            idle_pause_secs: 300,
            tolerance_pct: 3.0,
            ocr: OcrConfig::default(),
            parser: ParserConfig::default(),
            base_exp_table: default_base_table(),
            autostart: true,
            start_menu: true,
            always_on_top: false,
            save_debug_frames: false,
            hunt_enabled: true,
            hunt_min_alarm_secs: 120,
            hunt_flash: true,
            hunt_sound: false,
            compact: false,
            weight_full_pct: 68.0,
            weight_warn_pct: 67.0,
            weight_red_pct: default_weight_red(),
            weight_yellow_pct: default_weight_yellow(),
            telegram: TelegramConfig::default(),
            market: MarketConfig::default(),
            auto_install: false,
            game_priority: false,
            ui_language: "auto".into(),
            death_clips: false,
            death_clip_secs: crate::deathclip::DEATH_SECS_DEFAULT,
            woe_clips: false,
            woe_clip_secs: crate::deathclip::WOE_SECS_DEFAULT,
            woe_sound: false,
            woe_sound_others: false,
            mvp_timer: true,
            miniboss_sound: false,
            miniboss_overlay: true,
            navi_channel: String::new(),
            exp_from_bar: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn hunt_cfg(&self) -> crate::hunt::HuntConfig {
        crate::hunt::HuntConfig {
            enabled: self.hunt_enabled,
            min_alarm_secs: self.hunt_min_alarm_secs.max(30) as f64,
            ..Default::default()
        }
    }

    pub fn next_id(&self) -> u64 {
        self.characters.iter().map(|c| c.id).max().unwrap_or(0) + 1
    }

    pub fn load(path: &Path) -> AppConfig {
        let mut cfg: AppConfig = load_json_or_keep(path);
        // The game's table, whatever a saved file holds: it is fixed game data, nobody sets it.
        // Saved ones hold what the game asked before the patch of 12.11.2026 (2,500 for level 1,
        // 682,466,700 for 70, on up to 109), the ones saved before 1.3.217 from level 50 on only.
        cfg.base_exp_table = default_base_table();
        cfg.poll_ms = cfg.poll_ms.clamp(150, 5000);
        // 1.3.98 to 1.3.100 turned the player's 68 into 70 by themselves (there is no switch
        // for it, so a 70 is theirs): back to what the player set.
        if cfg.weight_full_pct == 70.0 {
            cfg.weight_full_pct = 68.0;
        }
        cfg.ocr.scale = cfg.ocr.scale.clamp(1, 6);
        // Before the single SP potion of the oldest files joins the lists: that one the player
        // chose. Until the next save writes the marker, the file still holds the old lists only,
        // so doing it again then is the same.
        cfg.telegram.migrate_pot_rules();
        cfg.telegram.migrate_sp_pots();
        cfg.telegram.drop_non_potions();
        if path.parent().is_some_and(|dir| cfg.telegram.apply_pots_mode_file(dir)) {
            let _ = cfg.save(path);
        }
        cfg
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        save_json(path, self).map_err(|e| e.to_string())
    }
}

/// Reads a JSON file of the tracker. A missing file gives the default; a file that cannot be read
/// as such (damaged, or written by something else) is kept as `<name>.defekt` before the default
/// is used, so saving the default later never destroys the only copy of the data.
pub fn load_json_or_keep<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(bytes) = std::fs::read(path) else { return T::default() };
    match serde_json::from_slice::<T>(&bytes) {
        Ok(v) => v,
        Err(_) => {
            let mut keep = path.as_os_str().to_owned();
            keep.push(".defekt");
            let _ = std::fs::write(PathBuf::from(keep), &bytes);
            T::default()
        }
    }
}

/// Serializes the partial writes of `config.json` (Telegram thread, market thread).
static PART_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Writes the Telegram settings into `config.json` and leaves everything else in it as it is.
/// Calls from different threads are serialized.
pub fn save_telegram(path: &Path, tg: &TelegramConfig) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.telegram = tg.clone();
    cfg.save(path)
}

/// Writes the setting of automatic updates into `config.json` and leaves everything else in it
/// as it is.
pub fn save_auto_install(path: &Path, on: bool) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.auto_install = on;
    cfg.save(path)
}

/// Writes the switch „Spiel-Prio“ into `config.json` and leaves everything else in it as it is.
pub fn save_game_priority(path: &Path, on: bool) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.game_priority = on;
    cfg.save(path)
}

/// Writes the switch of the death clips into `config.json` and leaves everything else in it as it
/// is.
pub fn save_death_clips(path: &Path, on: bool) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.death_clips = on;
    cfg.save(path)
}

/// Writes the characters whose EXP/h comes from the bar (`AppConfig::exp_from_bar`) into
/// `config.json` and leaves everything else in it as it is.
pub fn save_exp_from_bar(path: &Path, names: &[String]) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.exp_from_bar = names.to_vec();
    cfg.save(path)
}

/// Writes the switch of the WoE clips into `config.json` and leaves everything else in it as it is.
pub fn save_woe_clips(path: &Path, on: bool) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.woe_clips = on;
    cfg.save(path)
}

/// Writes the switches of the WoE sound (`AppConfig::woe_sound`, `woe_sound_others`) into
/// `config.json` and leaves everything else in it as it is.
pub fn save_woe_sound(path: &Path, on: bool, others: bool) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.woe_sound = on;
    cfg.woe_sound_others = others;
    cfg.save(path)
}

/// Writes the switch of the MVP timer (`AppConfig::mvp_timer`) into `config.json` and leaves
/// everything else in it as it is.
pub fn save_mvp_timer(path: &Path, on: bool) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.mvp_timer = on;
    cfg.save(path)
}

/// Writes the switch of the mini boss sound (`AppConfig::miniboss_sound`) into `config.json` and
/// leaves everything else in it as it is.
pub fn save_miniboss_sound(path: &Path, on: bool) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.miniboss_sound = on;
    cfg.save(path)
}

/// Writes the switch of the ring on the minimap (`AppConfig::miniboss_overlay`) into
/// `config.json` and leaves everything else in it as it is.
pub fn save_miniboss_overlay(path: &Path, on: bool) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.miniboss_overlay = on;
    cfg.save(path)
}

/// Writes the channel of the /navi commands (`AppConfig::navi_channel`) into `config.json` and
/// leaves everything else in it as it is.
pub fn save_navi_channel(path: &Path, c: Option<char>) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.navi_channel = c.map(String::from).unwrap_or_default();
    cfg.save(path)
}

/// Writes the lengths of the death clips and the WoE clips into `config.json` and leaves
/// everything else in it as it is.
pub fn save_clip_secs(path: &Path, death: u32, woe: u32) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.death_clip_secs = death;
    cfg.woe_clip_secs = woe;
    cfg.save(path)
}

/// Writes the language of the texts into `config.json` and leaves everything else in it as it is.
pub fn save_ui_language(path: &Path, code: &str) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.ui_language = code.to_string();
    cfg.save(path)
}

/// Writes the market settings into `config.json` and leaves everything else in it as it is.
pub fn save_market(path: &Path, market: &MarketConfig) -> Result<(), String> {
    let _guard = PART_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = AppConfig::load(path);
    cfg.market = market.clone();
    cfg.save(path)
}

/// Writes a JSON file of the tracker through a temporary file, so a crash or a full disk never
/// leaves half a file behind.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let s = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    write_replace(path, &s)
}

/// Writes `text` to `path` through a temporary file beside it (see `save_json`): the half that
/// touches the disk, for the writer thread (`crate::writer`) where the text was made elsewhere.
pub fn write_replace(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Folder for settings and logs: `%APPDATA%\Grindwatch` on Windows.
pub fn data_dir() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(p) = var("GRINDWATCH_HOME") {
        return p;
    }
    #[cfg(windows)]
    {
        if let Some(a) = var("APPDATA") {
            return a.join("Grindwatch");
        }
        if let Some(u) = var("USERPROFILE") {
            return u.join("AppData").join("Roaming").join("Grindwatch");
        }
    }
    if let Some(x) = var("XDG_CONFIG_HOME") {
        return x.join("grindwatch");
    }
    if let Some(h) = var("HOME") {
        return h.join(".config").join("grindwatch");
    }
    PathBuf::from(".")
}

/// Data folder of the versions before the rename (see `legacy`), unless `GRINDWATCH_HOME` sets
/// the folder by hand.
pub fn legacy_data_dir() -> Option<PathBuf> {
    use crate::legacy::OLD_UNIX_DIR_NAME;
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if var("GRINDWATCH_HOME").is_some() {
        return None;
    }
    #[cfg(windows)]
    {
        if let Some(a) = var("APPDATA") {
            return Some(a.join(crate::legacy::OLD_DIR_NAME));
        }
        if let Some(u) = var("USERPROFILE") {
            return Some(u.join("AppData").join("Roaming").join(crate::legacy::OLD_DIR_NAME));
        }
    }
    if let Some(x) = var("XDG_CONFIG_HOME") {
        return Some(x.join(OLD_UNIX_DIR_NAME));
    }
    var("HOME").map(|h| h.join(".config").join(OLD_UNIX_DIR_NAME))
}

pub fn avatar_path(name: &str) -> PathBuf {
    let safe: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '_' })
        .collect();
    data_dir().join("avatare").join(format!("{}.png", if safe.is_empty() { "_".into() } else { safe }))
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pots_mode_set_once_from_a_file_and_off_means_no_potions() {
        let dir = std::env::temp_dir().join(format!("grindwatch_cfg_pots_mode_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        std::fs::write(&p, r#"{"poll_ms": 700, "telegram": {"pot_rules": 2}}"#).unwrap();
        std::fs::write(dir.join("pots-modus.json"), r#"{"JustSage": true, "Goldpiggies": false, "Gregor_Kurzweilmann": null}"#).unwrap();
        let cfg = AppConfig::load(&p);
        assert_eq!(cfg.telegram.pots_mode("justsage"), Some(true));
        assert_eq!(cfg.telegram.pots_mode("Goldpiggies"), Some(false));
        assert_eq!(cfg.telegram.pots_mode("Gregor_Kurzweilmann"), None);
        // Saved at once, the file put aside: the next start keeps it and reads nothing again.
        assert!(dir.join("pots-modus.json.erledigt").exists() && !dir.join("pots-modus.json").exists());
        assert_eq!(AppConfig::load(&p).telegram.pots_mode("JustSage"), Some(true));
        // Off: no potions, nothing learnt; automatic again, they are back.
        let herb = "fffffffffffffffffff8f8f89493b45f609aa0a2ba847fcf605a98";
        std::fs::write(&p, format!(r#"{{"telegram": {{"pot_rules": 2, "sp_pot_items": {{"Gregor_Kurzweilmann": ["{herb}"], "JustSage": ["{herb}"]}}}}}}"#)).unwrap();
        std::fs::write(dir.join("pots-modus.json"), r#"{"JustSage": true, "Gregor_Kurzweilmann": false}"#).unwrap();
        let mut cfg = AppConfig::load(&p);
        let t = &mut cfg.telegram;
        assert!(t.pot_items("Gregor_Kurzweilmann", false).is_empty() && !t.pot_items("JustSage", false).is_empty());
        let cheese = crate::pots::sig_from_hex("fffffffffffffffffffef1dafad7aaefc8a0f4d3b2f8e4b5e2b48f").unwrap();
        assert!(!t.add_pot_item("Gregor_Kurzweilmann", true, &cheese));
        t.set_pots_mode("Gregor_Kurzweilmann", None);
        assert!(!t.pot_items("Gregor_Kurzweilmann", false).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The choice for the "Map gesamt" line: kills and Zeny without one (also from files of
    /// earlier versions), kept per character by name, the plain choice not written at all.
    #[test]
    fn map_total_choice_per_character() {
        let mut t: TelegramConfig = serde_json::from_str(r#"{"pot_rules": 2}"#).unwrap();
        assert_eq!(t.map_total("Sinx"), MapTotalShow { kills: true, zeny: true, dps: true, items: vec![] });
        let mut show = t.map_total("Sinx");
        show.kills = false;
        show.toggle_item("Witch Starsand");
        show.toggle_item("Jellopy");
        show.toggle_item("Jellopy");
        t.set_map_total("Sinx", show.clone());
        assert_eq!(show.items, ["Witch Starsand"]);
        assert_eq!(t.map_total("sinx"), show);
        assert_eq!(t.map_total("Other"), MapTotalShow::default());
        // Written and read back; a file without the item list reads an empty one.
        let back: TelegramConfig = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back.map_total("Sinx"), show);
        let old: MapTotalShow = serde_json::from_str(r#"{"kills": false}"#).unwrap();
        assert_eq!(old, MapTotalShow { kills: false, zeny: true, dps: true, items: vec![] });
        // Back to kills and Zeny: nothing kept.
        t.set_map_total("SINX", MapTotalShow::default());
        assert!(t.map_total.is_empty() && !serde_json::to_string(&t).unwrap().contains("map_total"));
    }

    /// The items chosen for messages: none in files of earlier versions (and none written then),
    /// ticked on and off by name whatever its case and signs, kept across saving.
    #[test]
    fn items_chosen_for_messages() {
        let mut t: TelegramConfig = serde_json::from_str(r#"{"pot_rules": 2}"#).unwrap();
        assert!(t.items_msg.is_empty() && !serde_json::to_string(&t).unwrap().contains("items_msg"));
        t.toggle_item_msg("Sieglouse Card");
        t.toggle_item_msg("Witch Starsand");
        assert!(t.wants_item("sieglouse card") && t.wants_item("Witch Starsand.") && !t.wants_item("Jeniffer Card"));
        t.toggle_item_msg("WITCH STARSAND");
        assert_eq!(t.items_msg, ["Sieglouse Card"]);
        let back: TelegramConfig = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back.items_msg, ["Sieglouse Card"]);
        assert!(!same_item("", ""), "no name is no item");
    }


    #[test]
    fn roundtrip_and_defaults() {
        let dir = std::env::temp_dir().join("grindwatch_cfg_test");
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("config.json");
        let d = AppConfig::load(&p);
        assert_eq!(d.characters.len(), 1);
        assert_eq!(d.base_exp_table.get(&70), Some(&577_729_800));
        assert_eq!(d.base_exp_table.get(&79), Some(&896_248_000));
        let mut c = d.clone();
        c.characters[0].chat = Some(Region { x: -1920, y: 100, w: 500, h: 180 });
        c.characters.push(CharacterConfig { id: c.next_id(), name: "Sinx".into(), ..Default::default() });
        c.save(&p).unwrap();
        let back = AppConfig::load(&p);
        assert_eq!(back, c);
        std::fs::write(&p, "{ kaputt").unwrap();
        let broken = AppConfig::load(&p);
        assert_eq!(broken, AppConfig::default());
        assert!(dir.join("config.json.defekt").exists());
        std::fs::write(&p, r#"{"poll_ms": 1, "characters": [{"name": "X"}]}"#).unwrap();
        let partial = AppConfig::load(&p);
        assert_eq!(partial.poll_ms, 150);
        assert_eq!(partial.characters[0].name, "X");
        assert_eq!(partial.characters[0].level, 50);
        assert_eq!(partial.base_exp_table.len(), 79);
    }

    /// A config.json saved before the patch of 12.11.2026 holds the old table (2,500 for level 1,
    /// 1.2 times per level up to 109), one saved before 1.3.217 only its levels from 50 on: either
    /// loads as the game's table of now, no old value left and no level missing.
    #[test]
    fn a_saved_table_loads_as_the_games() {
        let dir = std::env::temp_dir().join(format!("grindwatch_cfg_patch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        let mut old = ExpTable::new();
        let mut exp = 2_500u64;
        for level in 1..=109u32 {
            old.insert(level, exp);
            exp = exp * 12 / 10 / 100 * 100;
        }
        assert_eq!((old[&47], old[&69], old[&70], old[&109]), (10_302_000, 568_722_300, 682_466_700, 835_891_572_900));
        let from_50: ExpTable = old.iter().filter(|(l, _)| **l >= 50).map(|(l, e)| (*l, *e)).collect();
        for saved in [old, from_50] {
            std::fs::write(&p, serde_json::json!({ "base_exp_table": saved }).to_string()).unwrap();
            let cfg = AppConfig::load(&p);
            assert_eq!(cfg.base_exp_table, default_base_table());
            assert_eq!(crate::exptable::need(&cfg.base_exp_table, 47), Some(1_309_600));
            assert_eq!(crate::exptable::need(&cfg.base_exp_table, 70), Some(577_729_800));
            assert_eq!(crate::exptable::need(&cfg.base_exp_table, 79), Some(896_248_000));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telegram_settings_keep_the_rest_of_the_file() {
        let dir = std::env::temp_dir().join("grindwatch_cfg_tg_test");
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("config.json");
        // A config.json of an earlier version: no "telegram" yet, all switches default on.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&p, r#"{"poll_ms": 700, "weight_full_pct": 65.0}"#).unwrap();
        let old = AppConfig::load(&p);
        assert_eq!(old.telegram, TelegramConfig::default());
        assert!(!old.telegram.connected());
        assert!(old.telegram.weight_55 && old.telegram.weight_66 && old.telegram.dead_or_stopped && old.telegram.card);
        // A file of the version without the storage plan by Telegram: it comes on.
        let before = dir.join("config-vorher.json");
        std::fs::write(&before, r#"{"telegram": {"token": "", "plan_show": true, "weight_55": true}}"#).unwrap();
        assert!(AppConfig::load(&before).telegram.plan_msg);
        let mut tg = TelegramConfig { token: "123456:ABCdefGHIjklMNOpqrSTUvwxYZ0123456789".into(), chat_id: Some(77), ..Default::default() };
        tg.set_muted("Bandito", true);
        tg.set_muted("bandito", true);
        assert_eq!(tg.muted, vec!["bandito".to_string()]);
        assert!(tg.is_muted("Bandito"));
        // Marked as not looting: kept over a restart, one entry per character.
        tg.set_loots_nothing("V4nilla", true);
        tg.set_loots_nothing("v4nilla", true);
        assert_eq!(tg.no_loot, vec!["v4nilla".to_string()]);
        assert!(tg.loots_nothing("V4nilla") && !tg.loots_nothing("JustSage"));
        // Two characters whose names OCR cannot tell apart (Helly's Rogue "heIIyy" and Assassin
        // "helIyy") have a switch each.
        tg.set_loots_nothing("heIIyy", true);
        tg.set_muted("helIyy", true);
        assert!(tg.loots_nothing("heIIyy") && !tg.loots_nothing("helIyy"));
        assert!(tg.is_muted("helIyy") && !tg.is_muted("heIIyy"));
        tg.set_pots_mode("heIIyy", Some(false));
        assert_eq!((tg.pots_mode("heIIyy"), tg.pots_mode("helIyy")), (Some(false), None));
        tg.set_loots_nothing("heIIyy", false);
        tg.set_muted("helIyy", false);
        tg.set_pots_mode("heIIyy", None);
        save_telegram(&p, &tg).unwrap();
        let back = AppConfig::load(&p);
        assert_eq!(back.telegram, tg);
        assert_eq!(back.poll_ms, 700);
        assert_eq!(back.weight_full_pct, 65.0);
        // The player's 68 % stays; the 70 that 1.3.98 to 1.3.100 made of it goes back to 68.
        std::fs::write(&p, r#"{"poll_ms": 700, "weight_full_pct": 68.0}"#).unwrap();
        assert_eq!(AppConfig::load(&p).weight_full_pct, 68.0);
        std::fs::write(&p, r#"{"poll_ms": 700, "weight_full_pct": 70.0}"#).unwrap();
        assert_eq!(AppConfig::load(&p).weight_full_pct, 68.0);
        assert_eq!(AppConfig::default().weight_full_pct, 68.0);
        tg.set_muted("Bandito", false);
        assert!(tg.muted.is_empty());
        tg.set_loots_nothing("V4nilla", false);
        assert!(tg.no_loot.is_empty());
        // The token never shows in debug output.
        let dbg = format!("{:?} {:?}", back, back.telegram);
        assert!(!dbg.contains("ABCdef"), "{}", dbg);
    }

    #[test]
    fn market_settings_keep_the_rest_of_the_file() {
        let dir = std::env::temp_dir().join(format!("grindwatch_cfg_market_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("config.json");
        std::fs::create_dir_all(&dir).unwrap();
        // A file of an earlier version: sharing on, no server, no address yet.
        std::fs::write(&p, r#"{"poll_ms": 700}"#).unwrap();
        let old = AppConfig::load(&p);
        assert!(old.market.share && !old.market.server_on && old.market.server_url.is_empty());
        assert_eq!(old.market.server_bind, "127.0.0.1:8787");
        let m = MarketConfig { server_url: "https://markt.example.de".into(), upload_key: "geheim123".into(), server_key: "auch-geheim".into(), ..Default::default() };
        save_market(&p, &m).unwrap();
        let back = AppConfig::load(&p);
        assert_eq!(back.market, m);
        assert_eq!(back.poll_ms, 700);
        let dbg = format!("{:?}", back);
        assert!(!dbg.contains("geheim"), "{}", dbg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Automatic updates are off until the player turns them on. The `auto_update: true` that
    /// 1.3.103 wrote into every file it saved was its default, no choice: it stays unread.
    #[test]
    fn automatic_updates_are_off_until_turned_on() {
        let dir = std::env::temp_dir().join(format!("grindwatch_cfg_auto_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("config.json");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!AppConfig::default().auto_install);
        std::fs::write(&p, r#"{"poll_ms": 700, "auto_update": true}"#).unwrap();
        assert!(!AppConfig::load(&p).auto_install);
        save_auto_install(&p, true).unwrap();
        let back = AppConfig::load(&p);
        assert!(back.auto_install);
        assert_eq!(back.poll_ms, 700);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The death clips are off until the player turns them on, and the switch is kept.
    #[test]
    fn miniboss_messages_are_off_until_turned_on() {
        use crate::notify::Category;
        assert!(!TelegramConfig::default().miniboss_msg);
        // A file of an earlier version: no such switch, so off.
        let old: TelegramConfig = serde_json::from_str(r#"{"mvp_msg": true}"#).unwrap();
        assert!(!old.miniboss_msg && !old.wants(Category::Miniboss) && old.wants(Category::Mvp));
        let mut on = old.clone();
        on.miniboss_msg = true;
        assert!(on.wants(Category::Miniboss));
        let back: TelegramConfig = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.miniboss_msg && back.mvp_msg);
    }

    /// The user (02.12.2026), card messages off: a message when a character finds a mini boss's
    /// card, by its own switch (the MVP page), off until turned on; the other cards stay quiet,
    /// and with the card messages on every card goes as before.
    #[test]
    fn a_mini_boss_card_goes_out_with_its_own_switch() {
        use crate::notify::{Category, Note};
        let card = |name: &str| Note { char: "Khabib_Normagomedov".into(), category: Category::Card, key: format!("card:{name}"), text: name.into(), item: Some(name.into()) };
        assert!(!TelegramConfig::default().miniboss_card_msg);
        let old: TelegramConfig = serde_json::from_str(r#"{"card": false}"#).unwrap();
        assert!(!old.miniboss_card_msg && !old.wants_note(&card("Sieglouse Card")));
        let mut on = old.clone();
        on.miniboss_card_msg = true;
        for boss in ["Sieglouse Card", "Orc General Card", "Extra Joker Card", "jeniffer card"] {
            assert!(on.wants_note(&card(boss)), "{boss}");
        }
        for other in ["Bathory Card", "Joker Card"] {
            assert!(!on.wants_note(&card(other)), "{other}");
        }
        let item = Note { category: Category::Item, ..card("Sieglouse Card") };
        assert!(!on.wants_note(&item), "a chosen item is told by its list only");
        let back: TelegramConfig = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.miniboss_card_msg && !back.card);
        let all = TelegramConfig { card: true, ..TelegramConfig::default() };
        assert!(all.wants_note(&card("Bathory Card")) && all.wants_note(&card("Sieglouse Card")));
    }

    #[test]
    fn death_clips_are_off_until_turned_on() {
        let dir = std::env::temp_dir().join(format!("grindwatch_cfg_clips_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("config.json");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!AppConfig::default().death_clips);
        std::fs::write(&p, r#"{"poll_ms": 700}"#).unwrap();
        assert!(!AppConfig::load(&p).death_clips);
        save_death_clips(&p, true).unwrap();
        let back = AppConfig::load(&p);
        assert!(back.death_clips);
        assert_eq!(back.poll_ms, 700);
        // The WoE clips and both lengths, the same way.
        assert!(!back.woe_clips);
        assert_eq!((back.death_clip_secs, back.woe_clip_secs), (15, 20));
        save_woe_clips(&p, true).unwrap();
        save_clip_secs(&p, 30, 45).unwrap();
        let back = AppConfig::load(&p);
        assert!(back.death_clips && back.woe_clips);
        assert_eq!((back.death_clip_secs, back.woe_clip_secs), (30, 45));
        // The characters whose EXP/h comes from the bar: none until a click, then kept.
        assert!(back.exp_from_bar.is_empty());
        save_exp_from_bar(&p, &["-Sandra-".to_string(), "Holycashcow".to_string()]).unwrap();
        let back = AppConfig::load(&p);
        assert_eq!(back.exp_from_bar, ["-Sandra-", "Holycashcow"]);
        assert!(back.death_clips && back.woe_clips);
        // The mini boss sound: off until turned on, then kept with the rest.
        assert!(!AppConfig::default().miniboss_sound && !back.miniboss_sound);
        save_miniboss_sound(&p, true).unwrap();
        let back = AppConfig::load(&p);
        assert!(back.miniboss_sound && back.death_clips && back.woe_clips);
        assert!(!AppConfig::default().woe_sound && !back.woe_sound && !back.woe_sound_others);
        save_woe_sound(&p, true, true).unwrap();
        let back = AppConfig::load(&p);
        assert!(back.woe_sound && back.woe_sound_others && back.miniboss_sound && back.woe_clips);
        assert_eq!(back.exp_from_bar, ["-Sandra-", "Holycashcow"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_single_sp_potion_of_old_files_is_kept() {
        let dir = std::env::temp_dir().join(format!("grindwatch_cfg_pots_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        let herb = "fffffffffffffffffff8f8f89493b45f609aae97bf847fcf664c99";
        let red = "fffffffbf7f5fcfbfafffefed5c6bad5c2bcc0a8a4d7a192b86a5a";
        std::fs::write(&p, format!(r#"{{"telegram": {{"sp_pots": ["JustSage", "Sinx"], "sp_pot_item": {{"JustSage": "{}"}}}}}}"#, herb)).unwrap();
        let old = AppConfig::load(&p);
        assert!(old.telegram.sp_pot_item.is_empty());
        assert_eq!(old.telegram.sp_items("JustSage"), &[herb.to_string()]);
        assert_eq!(old.telegram.sp_items("justsage"), &[herb.to_string()]);
        assert!(old.telegram.sp_items("Sinx").is_empty());
        // Saved again: only the new key is written, and the choice stays.
        old.save(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("sp_pot_item\""), "{}", text);
        let back = AppConfig::load(&p);
        assert_eq!(back, old);
        // A second item joins, a variant of the first is no new item; removing one remembers it.
        let mut tg = back.telegram;
        let sig = |h: &str| crate::pots::sig_from_hex(h).unwrap();
        assert!(tg.add_sp_item("JustSage", &sig(red)));
        assert!(!tg.add_sp_item("JustSage", &sig("fffffffffffffffffff8f8f89493b45f609aae97bf847fcf6c59a1")));
        assert_eq!(tg.sp_sigs("JustSage"), vec![sig(herb), sig(red)]);
        tg.remove_sp_item("JustSage", &sig(red));
        assert_eq!(tg.sp_items("JustSage"), &[herb.to_string()]);
        assert!(tg.sp_removed("JustSage", &sig(red)));
        assert!(!tg.sp_removed("JustSage", &sig(herb)));
        assert!(tg.add_sp_item("JustSage", &sig(red)));
        assert!(!tg.sp_removed("JustSage", &sig(red)));
        assert!(tg.sp_pot_removed.is_empty());
        // Recognized as heal potion after all: one item is never both.
        assert!(tg.add_pot_item("JustSage", true, &sig(red)));
        assert_eq!(tg.pot_items("JustSage", true), &[red.to_string()]);
        assert_eq!(tg.sp_items("JustSage"), &[herb.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn potion_lists_of_the_lax_rules_are_learnt_anew_once() {
        let dir = std::env::temp_dir().join(format!("grindwatch_cfg_pot_rules_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        let herb = "fffffffffffffffffff8f8f89493b45f609aae97bf847fcf664c99";
        let wing = "ffffffffffffffffffffffff9b9b9bb7b7b7c8cdd6616161636364";
        let honey = "fdfcfcfbf7e7f0e9e0eee3d5eadaaac4a88ae2cbc2cba89a8e6e6d";
        let red = "fffffffbf7f5fcfbfafffefed5c6bad5c2bcc0a8a4d7a192b86a5a";
        let sig = |h: &str| crate::pots::sig_from_hex(h).unwrap();
        // Lists learnt with the lax rules: JustSage's Fly Wing, Goldpiggies's Honey.
        std::fs::write(
            &p,
            format!(
                r#"{{"poll_ms": 700, "telegram": {{"sp_pot_items": {{"JustSage": ["{herb}", "{wing}"]}}, "hp_pot_items": {{"Goldpiggies": ["{honey}"]}}, "sp_pot_removed": {{"JustSage": ["{red}"]}}}}}}"#
            ),
        )
        .unwrap();
        let old = AppConfig::load(&p);
        assert!(old.telegram.sp_pot_items.is_empty() && old.telegram.hp_pot_items.is_empty());
        // Fly Wings never stay in a list, not even among what the player took out.
        let fly = "ffffffffffffffffffffffff9b9b9bb7b7b7c8cdd6616161636364";
        std::fs::write(&p, format!(r#"{{"poll_ms": 700, "telegram": {{"pot_rules": 2, "sp_pot_items": {{"JustSage": ["{herb}", "{fly}"], "Sinx": ["{fly}"]}}, "hp_pot_removed": {{"Sinx": ["{fly}"]}}, "sp_pot_removed": {{"JustSage": ["{red}"]}}}}}}"#)).unwrap();
        let cfg = AppConfig::load(&p);
        assert_eq!(cfg.telegram.sp_items("JustSage"), &[herb.to_string()]);
        assert!(cfg.telegram.sp_pot_items.get("Sinx").is_none() && cfg.telegram.hp_pot_removed.is_empty());
        let mut t = cfg.telegram;
        assert!(!t.add_sp_item("JustSage", &sig(fly)) && !t.add_pot_item("Sinx", true, &sig(fly)));
        assert_eq!(old.telegram.pot_rules, POT_RULES);
        // What the player took out stays out.
        assert!(old.telegram.sp_removed("JustSage", &sig(red)));
        // Nothing known: automatic pots mode is off.
        let mut tg = old.telegram.clone();
        assert!(!tg.pots_active("JustSage") && !tg.pots_auto("JustSage"));
        // Learnt anew and saved: kept from then on, automatic pots mode on.
        assert!(tg.add_sp_item("JustSage", &sig(herb)));
        assert!(tg.pots_active("JustSage") && tg.pots_active("justsage"));
        save_telegram(&p, &tg).unwrap();
        let back = AppConfig::load(&p);
        assert_eq!(back.telegram.sp_items("JustSage"), &[herb.to_string()]);
        assert_eq!(back.poll_ms, 700);
        // Set by the player: on without any potion known, off with them.
        tg.set_pots_mode("Gregor_Kurzweilmann", Some(true));
        tg.set_pots_mode("justsage", Some(false));
        assert!(tg.pots_active("Gregor_Kurzweilmann") && !tg.pots_active("JustSage"));
        assert_eq!(tg.pots_mode("JustSage"), Some(false));
        assert_eq!(tg.pots_mode.len(), 2);
        save_telegram(&p, &tg).unwrap();
        assert_eq!(AppConfig::load(&p).telegram, tg);
        // Automatic again.
        tg.set_pots_mode("JustSage", None);
        assert!(tg.pots_mode("JustSage").is_none() && tg.pots_active("JustSage"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn converters_per_char_are_kept() {
        use crate::pots::Element;
        let dir = std::env::temp_dir().join(format!("grindwatch_cfg_conv_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        // A converter that an earlier version learnt as SP potion leaves the potions.
        let herb = "fffffffffffffffffff8f8f89493b45f609aae97bf847fcf664c99";
        let fire = "fefbf8fbeedefaf3e0fbf6edcd9a88e3ceb2e9e4daebcfafdcc3a4";
        std::fs::write(&p, format!(r#"{{"telegram": {{"pot_rules": 2, "sp_pot_items": {{"Bandito": ["{herb}", "{fire}"]}}}}}}"#)).unwrap();
        let mut cfg = AppConfig::load(&p);
        assert_eq!(cfg.telegram.sp_items("Bandito"), &[herb.to_string()]);
        let tg = &mut cfg.telegram;
        assert!(tg.conv_elements("Bandito").is_empty());
        assert!(tg.add_conv("Bandito", Element::Fire));
        assert!(!tg.add_conv("Bandito", Element::Fire));
        assert!(tg.add_conv("Bandito", Element::Wind));
        assert_eq!(tg.conv_elements("Bandito"), vec![Element::Fire, Element::Wind]);
        assert!(tg.conv_elements("Lisel_Hexe").is_empty());
        // Taken out by the player: gone, and marked so it is not learnt again.
        tg.remove_conv("Bandito", Element::Wind);
        assert_eq!(tg.conv_elements("Bandito"), vec![Element::Fire]);
        assert!(tg.conv_removed("Bandito", Element::Wind) && !tg.conv_removed("Bandito", Element::Fire));
        cfg.save(&p).unwrap();
        let back = AppConfig::load(&p).telegram;
        assert_eq!(back.conv_elements("Bandito"), vec![Element::Fire]);
        assert!(back.conv_removed("Bandito", Element::Wind));
        // Added again by hand: counted again.
        let mut back = back;
        assert!(back.add_conv("Bandito", Element::Wind));
        assert!(!back.conv_removed("Bandito", Element::Wind));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_data_files_are_kept() {
        use std::collections::BTreeMap;
        let dir = std::env::temp_dir().join(format!("grindwatch_json_keep_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("loot-maps.json");
        let empty: BTreeMap<String, u32> = load_json_or_keep(&p);
        assert!(empty.is_empty(), "missing file: default");
        assert!(!dir.join("loot-maps.json.defekt").exists());
        let mut m = BTreeMap::new();
        m.insert("Jürgens Map".to_string(), 7u32);
        save_json(&p, &m).unwrap();
        assert!(!dir.join("loot-maps.json.tmp").exists());
        assert_eq!(load_json_or_keep::<BTreeMap<String, u32>>(&p), m);
        std::fs::write(&p, b"{\"a\": 1, kaputt").unwrap();
        let back: BTreeMap<String, u32> = load_json_or_keep(&p);
        assert!(back.is_empty());
        assert_eq!(std::fs::read(dir.join("loot-maps.json.defekt")).unwrap(), b"{\"a\": 1, kaputt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every sound and message switch is off in a fresh or an old config (one written before the
    /// switch existed): no sound, no message nobody turned on. The leech mode only for the
    /// characters switched on, kept over a restart, one entry per character.
    #[test]
    fn sounds_and_leeches_only_when_switched_on() {
        let fresh = AppConfig::default();
        assert!(!fresh.miniboss_sound && !fresh.woe_sound && !fresh.hunt_sound);
        assert!(!fresh.telegram.miniboss_msg && !fresh.telegram.miniboss_card_msg && fresh.telegram.leech.is_empty());
        let dir = std::env::temp_dir().join(format!("grindwatch_leech_cfg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        std::fs::write(&p, r#"{"poll_ms": 700, "telegram": {"no_loot": ["Mafioso"]}}"#).unwrap();
        let old = AppConfig::load(&p);
        assert!(!old.miniboss_sound && !old.woe_sound && old.telegram.leech.is_empty());
        for name in ["Mafioso", "HolyMorningStar", ""] {
            assert!(!old.telegram.is_leech(name), "{name}");
        }
        let mut tg = old.telegram.clone();
        tg.set_leech("Mafioso", true);
        tg.set_leech("mafioso", true);
        assert_eq!(tg.leech.len(), 1);
        assert!(tg.is_leech("Mafioso") && !tg.is_leech("HolyMorningStar"));
        save_telegram(&p, &tg).unwrap();
        let back = AppConfig::load(&p);
        assert!(back.telegram.is_leech("Mafioso") && !back.telegram.is_leech("Knechtus_Maximus"));
        assert!(!back.miniboss_sound, "the leech switch turns no other sound on");
        tg.set_leech("Mafioso", false);
        save_telegram(&p, &tg).unwrap();
        let off = AppConfig::load(&p);
        assert!(off.telegram.leech.is_empty() && !off.telegram.is_leech("Mafioso"));
        // Nothing written for an empty list (old trackers read the file as before).
        assert!(!std::fs::read_to_string(&p).unwrap().contains("\"leech\""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn default_weight_red() -> f64 {
    60.0
}

fn default_weight_yellow() -> f64 {
    50.0
}
