pub mod itemsearch;
pub mod affixquery;
pub mod bar;
pub mod basicinfo;
pub mod barsteps;
pub mod cards;
pub mod classes;
pub mod character;
pub mod chatbox;
pub mod chatwins;
#[cfg(test)]
mod chatsim;
pub mod config;
pub mod display;
pub mod exptable;
pub mod expratio;
pub mod funnel;
pub mod gear;
pub mod help;
pub mod hits;
pub mod dps;
pub mod i18n;
pub mod hotbar;
pub mod hud;
pub mod hunt;
pub mod imageops;
pub mod inventory;
pub mod itemdesc;
pub mod itemicons;
pub mod killreplay;
pub mod killshare;
pub mod kurznamen;
pub mod kurznamen_spiel;
pub mod lines;
pub mod lobby;
pub mod loot;
pub mod lub;
pub mod legacy;
pub mod lootlog;
pub mod lootmap;
pub mod minimap;
pub mod market;
pub mod mvp;
pub mod miniboss;
pub mod leech;
pub mod sound;
pub mod bossmarks;
pub mod market_net;
pub mod market_ocr;
pub mod marketcheck;
pub mod marketrec;
pub mod logreport;
pub mod debugreq;
pub mod delta;
pub mod diagreport;
pub mod marketreport;
pub mod market_server;
pub mod partnerfeed;
pub mod mapnames;
pub mod mapshare;
pub mod mapstay;
pub mod maptex;
pub mod mobbars;
pub mod emblems;
pub mod woesound;
pub mod namebook;
pub mod namereport;
pub mod names;
pub mod notify;
pub mod ocrlang;
pub mod options;
pub mod parser;
pub mod pixel;
pub mod portrait;
pub mod pricealarm;
pub mod pots;
pub mod pricebook;
pub mod rozero;
pub mod deathbox;
pub mod deathclip;
pub mod session;
pub mod statusicons;
pub mod stall;
pub mod storageplan;
pub mod telegram;
pub mod textfile;
pub mod throttle;
pub mod traffic;
#[doc(hidden)]
pub mod testdata;
pub mod setup;
pub mod uifont;
pub mod uiscale;
pub mod update;
pub mod updateblock;
pub mod util;
pub mod vitals;
pub mod weightlog;
pub mod windownames;
pub mod writer;
pub mod sprite;
pub mod castwatch;
pub mod verbrauch;
pub mod prognose;
pub mod levelrun;
pub mod pace;
pub mod fps;
pub mod needbook;
pub mod whatsapp;

#[cfg(windows)]
pub mod win;

pub mod accesslog;
pub mod csvlog;
pub mod autodetect;

#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub trait Ocr {
    fn recognize_lines(&mut self, img: &imageops::Gray) -> Result<Vec<TextLine>, String>;

    fn recognize(&mut self, img: &imageops::Gray) -> Result<Vec<String>, String> {
        Ok(self.recognize_lines(img)?.into_iter().map(|l| l.text).collect())
    }
}
