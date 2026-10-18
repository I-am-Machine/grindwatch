// Grindwatch bridge for the Landgris RO Calculator.
//
// The tracker opens the calculator's own website (https://landgris.github.io/ROCalculator/) in a
// browser window of its own and adds this script to the page through the browser's DevTools
// protocol, before the page's scripts run. It never touches the game. It:
//  - shows a small panel with what the tracker read for a character (level, stats, equipment)
//    and puts that into the calculator on request ("Charakter übernehmen"),
//  - counts changes to the calculator's own storage (equipment list, saved sets), so the
//    tracker can keep a copy of it in its data folder,
//  - restores that copy into an empty profile (a new PC, a deleted browser profile),
//  - keeps the page free of donation buttons and dialogs (the player asked for that; the credit
//    to Landgris with the source and licence links stays in the panel), and gives it a compact
//    dark look for a window over the game ("Kompaktansicht", can be switched off in the panel).
// The calculator itself is unchanged: everything goes through its Vue instance (`evue`) and the
// same methods its buttons call; the look is a style sheet on top of the page's own.
(function () {
    'use strict';
    if (window.top !== window || window.__roTracker) return;
    if (location.pathname.indexOf('/ROCalculator') !== 0 && !/[?&]rotracker\b/.test(location.search)) return;

    var KEYS = /^(StoreDB_|roCalcSettings$|uiLocale$|consumableBookmarks$)/;
    var TITLE = 'Landgris Rechner (Grindwatch)';
    var SOURCE_URL = 'https://github.com/Landgris/ROCalculator';
    var LICENSE_URL = 'https://github.com/Landgris/ROCalculator/blob/gh-pages/gpl-3.0.txt';
    var STATS = ['STR', 'AGI', 'VIT', 'INT', 'DEX', 'LUK'];
    var T = window.__roTracker = { v: 1, payload: null, applied: 0, dirty: 0, lastName: null, keepClass: null, note: '' };

    // The panel's texts in the tracker's language: the tracker puts in its language ("de", "en",
    // "fr", "es") and the translations by German text (see `bridge_texts` in calc.rs). L() gives
    // a text with {0}, {1} filled in; German where a translation is missing.
    var LANG = /*LANG*/'de';
    var TEXTS = /*TEXTS*/{};
    function L(de) {
        var t = Object.prototype.hasOwnProperty.call(TEXTS, de) ? TEXTS[de] : de, args = arguments;
        return t.replace(/\{(\d)\}/g, function (m, i) { return args[+i + 1] == null ? '' : String(args[+i + 1]); });
    }

    var store = window.localStorage;
    var setItem = Storage.prototype.setItem;
    var removeItem = Storage.prototype.removeItem;
    try {
        Storage.prototype.setItem = function (k, v) {
            var r = setItem.apply(this, arguments);
            if (this === store && KEYS.test(k)) T.dirty++;
            return r;
        };
        Storage.prototype.removeItem = function (k) {
            var r = removeItem.apply(this, arguments);
            if (this === store && KEYS.test(k)) T.dirty++;
            return r;
        };
    } catch (e) { }

    // The tracker's copy of the calculator's storage, put in here by the tracker.
    var BACKUP = /*BACKUP*/null;
    try {
        var have = false;
        for (var i = 0; i < store.length; i++) if (/^StoreDB_/.test(store.key(i))) have = true;
        if (!have && BACKUP && typeof BACKUP === 'object') {
            Object.keys(BACKUP).forEach(function (k) {
                if (KEYS.test(k) && typeof BACKUP[k] === 'string') setItem.call(store, k, BACKUP[k]);
            });
            T.note = L('Gespeicherte Sets und Ausrüstung aus dem Tracker wiederhergestellt.');
            // The page read its storage already: once more, now with the copy.
            if (window.evue) location.reload();
        }
    } catch (e) { }

    // ---------------------------------------------------------------------------------------
    // The look: no donation UI (always), the compact dark skin (unless switched off)

    // Donation entry points: by what they do (the handler source of the page's own buttons and
    // dialogs, the same in every UI language), by link target and, as a fallback, by their text.
    var DONATE_URL = /buymeacoffee|pse\.is\/|paypal\.|ko-fi\.|patreon\./i;
    var DONATE_SRC = /buymeacoffee|pse\.is\/|paypal\.|ko-fi\.|patreon\.|['"]DonateDialog['"]/i;
    var DONATE_TEXT = /buy\s*me\s*a\s*coffee|贊助|赞助|\bdonat(e|ion)|\bspenden\b|\bdonar\b|faire un don|สนับสนุน|歐付寶|o'pay|toss a coin/i;

    // The tracker's palette (src/ui.rs: BG, SURFACE, LINE, TEXT, MUTED, BASE, JOB, GOOD, WARN, BAD).
    var BASE_CSS = `
:root {
  --rt-bg: #1a1c30; --rt-deep: #14162a; --rt-surface: #232642; --rt-raised: #2b2f52; --rt-line: #34385c; --rt-line2: #464c7c;
  --rt-text: #e9eaf4; --rt-muted: #969aba; --rt-dim: #6c7096; --rt-accent: #ffad21; --rt-job: #7bdee7;
  --rt-good: #6cd49a; --rt-warn: #ffc45c; --rt-bad: #ff6b5e;
  --rt-font: "Segoe UI", Inter, system-ui, -apple-system, "Microsoft JhengHei", "PingFang TC", sans-serif;
}
[data-rot-hide], [data-rot-dialog="donate"], a[href*="buymeacoffee"], a[href*="pse.is/"],
.el-dialog__wrapper:has(img[src*="giphy.com"]) { display: none !important; }
#rot-tabs { display: none; }

#ro-tracker { position: fixed; right: 10px; bottom: 10px; z-index: 1500; width: 288px; max-height: min(72vh, 600px);
  display: flex; flex-direction: column; box-sizing: border-box; background: #16182d; color: var(--rt-text);
  font: 12px/1.4 var(--rt-font); border: 1px solid var(--rt-line2); border-radius: 10px;
  box-shadow: 0 14px 36px rgba(0, 0, 0, .55); overflow: hidden; text-align: left; }
#ro-tracker.zu { width: auto; max-width: 288px; }
#ro-tracker * { box-sizing: border-box; }
#ro-tracker .rt-head { display: flex; align-items: center; gap: 8px; padding: 6px 10px; cursor: pointer; user-select: none;
  border-bottom: 1px solid var(--rt-line); }
#ro-tracker.zu .rt-head { border-bottom: 0; }
#ro-tracker .rt-dot { flex: 0 0 auto; width: 7px; height: 7px; border-radius: 50%; background: var(--rt-accent);
  box-shadow: 0 0 0 3px rgba(255, 173, 33, .18); }
#ro-tracker .rt-title { flex: 1 1 auto; min-width: 0; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
#ro-tracker .rt-title span { color: var(--rt-muted); font-weight: 400; }
#ro-tracker .rt-fold { color: var(--rt-muted); font-size: 10px; }
#ro-tracker .rt-body { padding: 8px 10px 9px; overflow: auto; }
#ro-tracker .rt-name { font-weight: 600; font-size: 13px; line-height: 1.3; }
#ro-tracker .rt-name span { color: var(--rt-muted); font-weight: 400; font-size: 12px; }
#ro-tracker .rt-small { font-size: 11px; color: var(--rt-muted); }
#ro-tracker .rt-small.warn { color: var(--rt-warn); }
#ro-tracker .rt-small.good { color: var(--rt-good); }
#ro-tracker .rt-need { margin-top: 7px; padding: 6px 8px; border-radius: 7px; background: rgba(255, 196, 92, .1);
  border: 1px solid rgba(255, 196, 92, .45); color: var(--rt-warn); font-size: 11.5px; }
#ro-tracker .rt-need b { display: block; margin-bottom: 2px; color: var(--rt-text); font-weight: 600; }
#ro-tracker .rt-need .rt-small { margin-top: 3px; }
#ro-tracker .rt-stats { display: grid; grid-template-columns: repeat(3, 1fr); gap: 3px; margin: 7px 0 3px; }
#ro-tracker .rt-stat { display: flex; justify-content: space-between; align-items: baseline; padding: 2px 6px; border-radius: 5px;
  background: var(--rt-surface); font-variant-numeric: tabular-nums; }
#ro-tracker .rt-stat b { color: var(--rt-muted); font-size: 10px; font-weight: 600; letter-spacing: .04em; }
#ro-tracker .rt-stat i { font-style: normal; color: var(--rt-good); font-size: 11px; }
#ro-tracker .rt-sec { display: flex; justify-content: space-between; margin: 9px 0 3px; font-size: 10px; font-weight: 600;
  letter-spacing: .07em; text-transform: uppercase; color: var(--rt-muted); }
#ro-tracker .rt-sec span { text-transform: none; letter-spacing: 0; font-weight: 400; }
#ro-tracker .rt-eq { display: grid; grid-template-columns: 66px 1fr auto; gap: 6px; padding: 1px 0; font-size: 11.5px; }
#ro-tracker .rt-eq > :first-child { color: var(--rt-muted); }
#ro-tracker .rt-eq > :nth-child(2) { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
#ro-tracker .rt-eq .ok { color: var(--rt-good); }
#ro-tracker .rt-eq .no { color: var(--rt-warn); }
#ro-tracker .rt-btns { display: flex; flex-wrap: wrap; gap: 4px; margin-top: 9px; }
#ro-tracker .rt-btn { flex: 1 1 auto; font: inherit; font-size: 12px; line-height: 16px; padding: 4px 10px; border-radius: 6px; cursor: pointer;
  background: var(--rt-raised); color: var(--rt-text); border: 1px solid var(--rt-line2); }
#ro-tracker .rt-btn:hover { background: #353a64; border-color: #5a618f; }
#ro-tracker .rt-btn.pri { flex-basis: 100%; background: var(--rt-accent); border-color: var(--rt-accent); color: #1a1c30; font-weight: 600; }
#ro-tracker .rt-btn.pri:hover { background: #ffbd4a; }
#ro-tracker .rt-link { margin-top: 8px; color: var(--rt-job); cursor: pointer; font-size: 11.5px; }
#ro-tracker .rt-seen div { font-size: 11.5px; padding: 1px 4px; border-radius: 4px; cursor: pointer; }
#ro-tracker .rt-seen div:hover { background: var(--rt-surface); }
#ro-tracker .rt-foot { display: flex; flex-wrap: wrap; align-items: center; gap: 2px 10px; margin-top: 9px; padding-top: 6px;
  border-top: 1px solid var(--rt-line); font-size: 10.5px; color: var(--rt-dim); }
#ro-tracker .rt-foot a, #ro-tracker .rt-foot u { color: var(--rt-muted); text-decoration: none; cursor: pointer; }
#ro-tracker .rt-foot a:hover, #ro-tracker .rt-foot u:hover { color: var(--rt-job); }
#ro-tracker .rt-foot .rt-skin { margin-left: auto; }
`;

    // The compact dark skin: the page's own colour variables in the tracker's palette, Element UI
    // (inputs, buttons, tabs, tables, dialogs, drop-downs) smaller and tighter, the four columns
    // side by side when they fit (else two, with tabs in the header to move between them), the
    // header one slim bar and the footer gone. Off ("Originalansicht"): this sheet is disabled.
    var SKIN_CSS = `
html:root {
  color-scheme: dark; --rt-head: 36px;
  --page-bg: var(--rt-bg); --text-color: var(--rt-text); --dialog-bg: #1e2137; --dialog-header-bg: var(--rt-surface);
  --dialog-header-text: var(--rt-text); --panel-bg: var(--rt-surface); --panel-bg2: #1d2b3d; --panel-accent: var(--rt-raised);
  --panel-accent-dark: #3a4275; --border-color: var(--rt-line); --subtitle-bg: #262a49; --input-bg: var(--rt-deep);
  --input-text: var(--rt-text); --skilllist-bg: var(--rt-deep); --row-bg: #1e2137; --skill-4th-bg: #3a3222;
  --preview-stat-bg: #1d3040; --skill-arg-bg: #1c3529; --enemy-group-color: var(--rt-muted);
}
html, body { background: var(--rt-bg) !important; color: var(--rt-text) !important; }
body { font: 12.5px/1.4 var(--rt-font); overflow: hidden !important; }
#App { min-width: 0 !important; }
#App, .el-dialog, .el-select-dropdown, .el-popper, .el-message, .el-message-box, .el-table, .el-input__inner,
.el-textarea__inner, .el-button, .el-tabs__item, .skillnametext { font-family: var(--rt-font) !important; }
::selection { background: rgba(255, 173, 33, .35); }
::-webkit-scrollbar { width: 8px; height: 8px; }
::-webkit-scrollbar-track, ::-webkit-scrollbar-corner { background: transparent !important; }
::-webkit-scrollbar-thumb { background: #3a3f68 !important; border-radius: 4px; border: 2px solid transparent; background-clip: padding-box !important; }
::-webkit-scrollbar-thumb:hover { background-color: #4c5288 !important; }
a, a:visited { color: var(--rt-job); }
[style*="color: red"] { color: var(--rt-bad) !important; }
[style*="color:rgb(29, 149, 170)"] { color: var(--rt-job) !important; }

/* header: one slim bar */
.ROCalTitle { height: var(--rt-head) !important; display: flex; align-items: center; box-sizing: border-box; padding: 0 8px;
  background: var(--rt-deep) !important; color: var(--rt-text) !important; border-bottom: 1px solid var(--rt-line); border-radius: 0 !important; }
.ROCalTitle > .el-row { flex: 1 1 auto; min-width: 0; display: flex !important; align-items: center !important;
  justify-content: flex-start !important; gap: 4px; margin: 0 !important; }
.ROCalTitle > .el-row > .el-col { flex: 0 0 auto; width: auto !important; max-width: none; padding: 0 !important; }
.ROCalTitle > .el-row > .el-col:empty { display: none; }
.ROCalTitle > .el-row > .el-col-6 { flex: 1 1 auto; min-width: 0; display: flex; justify-content: center; }
.ROCalTitle > .el-row > .el-col-6 > .effectline { min-height: 0; line-height: 18px !important; font-size: 11px; font-weight: 600;
  letter-spacing: .12em; text-transform: uppercase; color: var(--rt-dim); white-space: nowrap; }
.ROCalTitle > .el-row > .el-col.textcenter { font-size: 11px; color: var(--rt-muted); padding: 2px 8px !important;
  border: 1px solid var(--rt-line); border-radius: 999px; white-space: nowrap; }
.ROCalTitle .el-select { width: 104px !important; }
.ROCalTitle .el-button + .el-button { margin-left: 0 !important; }
.ROCalTitle .el-badge__content.is-dot { border: 0; }
.ROCalFooter, [data-rot-nav="welcome"] { display: none !important; }
#rot-tabs { display: none; gap: 2px; padding: 2px; border-radius: 8px; background: var(--rt-surface); border: 1px solid var(--rt-line); }
#rot-tabs button { font: 500 12px/18px var(--rt-font); padding: 2px 11px; border: 0; border-radius: 6px; cursor: pointer;
  background: transparent; color: var(--rt-muted); white-space: nowrap; }
#rot-tabs button:hover { color: var(--rt-text); }
#rot-tabs button.on { background: var(--rt-raised); color: var(--rt-text); box-shadow: inset 0 -2px 0 var(--rt-accent); }

/* the four columns: side by side when they fit, else two (or one) at a time */
.main-content-row { display: flex !important; flex-wrap: nowrap; gap: 6px; box-sizing: border-box; margin: 0 !important;
  padding: 6px 6px 0; height: calc(100vh - var(--rt-head)); overflow-x: auto; overflow-y: hidden;
  scroll-snap-type: x mandatory; scroll-padding: 0 6px; scrollbar-width: none; }
.main-content-row::-webkit-scrollbar { display: none; }
.main-content-row > .el-col { flex: 0 0 calc((100% - 18px) / 4); width: auto !important; max-width: none; min-width: 0;
  height: 100%; padding: 0 !important; display: flex; flex-direction: column; scroll-snap-align: start; }
.main-content-row > .el-col > :not(.el-scrollbar) { flex-shrink: 0; }
.main-content-row > .el-col > .el-scrollbar { flex: 1 1 auto; min-height: 0; display: flex; flex-direction: column; }
.main-content-row > .el-col > .el-scrollbar > .el-scrollbar__wrap { flex: 1 1 auto; height: auto !important; min-height: 0;
  overflow-y: auto !important; overflow-x: hidden !important; margin: 0 !important; }
.main-content-row > .el-col > .el-scrollbar > .el-scrollbar__wrap > .el-scrollbar__view { padding: 0 2px 14px 0 !important; }
@media (max-width: 1061px) {
  .main-content-row > .el-col { flex-basis: calc((100% - 12px) / 3); }
  #rot-tabs { display: flex; }
  .ROCalTitle > .el-row > .el-col.textcenter, .ROCalTitle > .el-row > .el-col-6 > .effectline { display: none !important; }
}
@media (max-width: 797px) {
  .main-content-row > .el-col { flex-basis: calc((100% - 6px) / 2); }
  [data-rot-nav="about"] { display: none !important; }
  .ROCalTitle .el-button { padding: 3px 7px !important; }
  #rot-tabs button { padding: 2px 8px; }
}
@media (max-width: 533px) { .main-content-row > .el-col { flex-basis: 100%; } }

/* the page's boxes and rows */
.el-row { margin-bottom: 2px; }
.el-row[style*="height"] { height: auto !important; }
.el-col { border-radius: 5px; }
/* in the columns' flex rows a button keeps its own width and the field next to it takes the rest */
.main-content-row .el-row--flex > .el-col:has(> .el-button:only-child) { flex: 0 0 auto; width: auto !important; max-width: none; }
.main-content-row .el-row--flex > .el-col:empty { flex-shrink: 1; min-width: 0; }
.el-select { width: 100%; }
.titlebox > .el-col:empty { display: none; }
.titlebox { flex-wrap: wrap; row-gap: 3px; padding-top: 2px !important; padding-bottom: 2px !important; }
.titlebox .el-button { font-size: 11px !important; padding: 2px 6px !important; }
.titlebox > .el-col { flex: 0 0 auto; width: auto !important; max-width: none; white-space: nowrap; display: flex; gap: 4px; align-items: center; }
.titlebox > .el-col:not(:has(.el-button)):not(:empty) { flex: 1 0 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; display: block; text-align: left !important; }
.titlebox > .el-col .el-button + .el-button { margin-left: 0 !important; }
.titlebox > .el-col:has(.el-icon-arrow-up, .el-icon-arrow-down) { order: -1; margin: 0 2px 0 -4px; }
.titlebox > .el-col:has(.el-button):not(:has(.el-icon-arrow-up, .el-icon-arrow-down)) { margin-left: auto; }
.titlebox .el-button--info { padding: 3px 5px !important; border-color: transparent !important; background: transparent !important; }
.titlebox .el-button--info:hover { background: rgba(255, 255, 255, .06) !important; color: var(--rt-accent) !important; }
.boxborder { padding: 4px !important; border: 1px solid var(--rt-line) !important; border-radius: 8px !important;
  background: rgba(35, 38, 66, .35); min-height: 0 !important; }
.titlebox { min-height: 30px !important; padding: 0 4px 0 8px !important; margin: 0 0 4px !important; box-sizing: border-box;
  background: linear-gradient(180deg, #2a2e51, #232642) !important; border: 1px solid var(--rt-line) !important;
  border-radius: 7px !important; color: var(--rt-text) !important; font-weight: 600; font-size: 12.5px; letter-spacing: .02em; }
.subtitlebox { min-height: 26px !important; border-color: var(--rt-line) !important; border-radius: 6px !important; }
.statusbox, .optionbox, .optionsubbox { min-height: 28px !important; border-radius: 6px !important; }
.statusbox { border: 1px solid transparent !important; background-color: rgba(35, 38, 66, .55); margin-bottom: 2px !important; }
.optionbox { border-color: var(--rt-line) !important; }
.grid-content { min-height: 0 !important; }
.row-bg { padding: 4px 0 !important; }
.effectline { line-height: 24px !important; }
.equip-titlebox-fix { margin-top: 0 !important; }
.equip-jump-row { padding: 0 0 4px !important; }
.equip-slot-label { font-size: 11.5px !important; line-height: 22px !important; color: var(--rt-muted); letter-spacing: .03em; }
.equip-clear-icon-btn.el-button.is-circle { padding: 3px !important; font-size: 10px !important; }
.statusbox[style*="limegreen"] { min-height: 34px !important; color: var(--rt-good) !important; font-size: 17px !important;
  font-weight: 600; font-variant-numeric: tabular-nums; background: rgba(108, 212, 154, .07) !important; }
.skillnametext { font-size: 14px !important; color: var(--rt-accent) !important; }
.skilltag { border-color: rgba(108, 212, 154, .45) !important; }
.detail-summary { color: var(--rt-job) !important; }
.detail-breakdown-item { color: var(--rt-muted) !important; font-size: 11px !important; }
.previeweffectbox { background: var(--rt-raised) !important; border-color: var(--rt-line) !important; color: var(--rt-text) !important; }
.goldbox { background: rgba(255, 173, 33, .1) !important; color: var(--rt-text) !important; }
.obsidianbox { background: rgba(123, 222, 231, .08) !important; color: var(--rt-text) !important; }
.Attribute .statusbox > .el-col:not(.bg-purple-light) { font-weight: 600; font-variant-numeric: tabular-nums; }
.statusbox > .bg-purple-light { background: transparent !important; color: var(--rt-muted); }
/* the headline results (the page marks their labels with bg-purple) */
.statusbox:has(> .el-col.bg-purple) { background: linear-gradient(90deg, rgba(255, 173, 33, .12), rgba(255, 173, 33, .03)) !important;
  border-color: rgba(255, 173, 33, .22) !important; }
.statusbox > .el-col.bg-purple { background: transparent !important; color: var(--rt-text); font-weight: 600; }
.statusbox:has(> .el-col.bg-purple) > .el-col:not(.bg-purple) { color: var(--rt-accent); font-size: 14px; font-weight: 700;
  font-variant-numeric: tabular-nums; letter-spacing: .01em; }
.panel-switch-btns { height: auto !important; margin: 0 0 4px !important; padding: 2px !important; gap: 2px;
  background: var(--rt-surface) !important; border: 1px solid var(--rt-line); border-radius: 8px !important; box-shadow: none !important; }
html .panel-switch-btns .el-button { height: 26px !important; margin: 0 !important; padding: 0 6px !important; border: 0 !important;
  border-radius: 6px !important; font-size: 12px !important; font-weight: 600; letter-spacing: 0;
  background: transparent !important; color: var(--rt-muted) !important; box-shadow: none !important; }
html .panel-switch-btns .el-button:hover { color: var(--rt-text) !important; }
html .panel-switch-btns .el-button--primary { background: var(--rt-accent) !important; color: #1a1c30 !important; }
.panel-mode-btns .el-button + .el-button { margin-left: 2px !important; }

/* Element UI: inputs */
.el-input { font-size: 12px !important; }
.el-input__inner, .el-textarea__inner { background: var(--rt-deep) !important; border: 1px solid var(--rt-line) !important;
  color: var(--rt-text) !important; border-radius: 5px !important; font-size: 12px !important; }
.el-input__inner { height: 26px !important; line-height: 26px !important; padding: 0 8px !important; }
.el-textarea__inner { padding: 5px 8px !important; line-height: 1.45 !important; }
.el-input__inner:hover, .el-textarea__inner:hover { border-color: var(--rt-line2) !important; }
.el-input__inner:focus, .el-textarea__inner:focus, .el-select .el-input.is-focus .el-input__inner {
  border-color: var(--rt-accent) !important; box-shadow: 0 0 0 2px rgba(255, 173, 33, .14); }
.el-input__inner::placeholder, .el-textarea__inner::placeholder { color: #5d6288 !important; }
.el-input.is-disabled .el-input__inner, .el-textarea.is-disabled .el-textarea__inner { background: #1b1d33 !important;
  border-color: #2a2d4a !important; color: var(--rt-muted) !important; }
.el-input__icon { line-height: 26px !important; width: 16px !important; color: var(--rt-muted); }
.el-input__suffix { right: 3px !important; }
.el-input--suffix .el-input__inner { padding-right: 20px !important; }
.el-select .el-input__inner { padding-left: 7px !important; }
.el-input--prefix .el-input__inner { padding-left: 24px !important; }
.el-select .el-input .el-select__caret { color: var(--rt-muted) !important; font-size: 12px !important; }
.el-select .el-tag { background: var(--rt-raised) !important; border-color: var(--rt-line2) !important; color: var(--rt-text) !important; }
.el-input-number { line-height: 24px !important; }
.el-input-number .el-input__inner { padding: 0 26px !important; text-align: center; }
.el-input-number__decrease, .el-input-number__increase { width: 22px !important; line-height: 24px !important; font-size: 11px !important;
  background: var(--rt-surface) !important; color: var(--rt-muted) !important; border-color: var(--rt-line) !important; }
.el-input-number__decrease:hover, .el-input-number__increase:hover { color: var(--rt-accent) !important; }
.el-input-number.is-controls-right .el-input__inner { padding: 0 28px 0 8px !important; }
.el-input-number.is-controls-right .el-input-number__decrease, .el-input-number.is-controls-right .el-input-number__increase {
  line-height: 12px !important; height: 12px; }

/* buttons */
.el-button { font-size: 12px !important; line-height: 16px !important; padding: 4px 10px !important; border-radius: 5px !important;
  background: var(--rt-raised) !important; border: 1px solid var(--rt-line2) !important; color: var(--rt-text) !important;
  font-weight: 500; transition: background .12s, border-color .12s, color .12s; }
.el-button + .el-button { margin-left: 4px !important; }
.el-button:hover, .el-button:focus { background: #353a64 !important; border-color: #5a618f !important; color: #fff !important; }
.el-button--mini { padding: 3px 8px !important; }
.el-button--big { padding: 6px 14px !important; }
.el-button.is-round { border-radius: 999px !important; }
.el-button.is-circle { padding: 5px !important; border-radius: 50% !important; }
.el-button--mini.is-circle { padding: 4px !important; }
.el-button--primary { background: var(--rt-accent) !important; border-color: var(--rt-accent) !important; color: #1a1c30 !important; font-weight: 600; }
.el-button--primary:hover, .el-button--primary:focus { background: #ffbd4a !important; border-color: #ffbd4a !important; color: #1a1c30 !important; }
.el-button--primary.is-plain { background: rgba(255, 173, 33, .1) !important; border-color: rgba(255, 173, 33, .45) !important;
  color: var(--rt-accent) !important; font-weight: 500; }
.el-button--primary.is-plain:hover { background: rgba(255, 173, 33, .2) !important; }
.el-button--success { background: rgba(108, 212, 154, .13) !important; border-color: rgba(108, 212, 154, .42) !important; color: var(--rt-good) !important; }
.el-button--success:hover { background: rgba(108, 212, 154, .22) !important; color: #8ce6b4 !important; }
.el-button--warning { background: rgba(255, 196, 92, .12) !important; border-color: rgba(255, 196, 92, .42) !important; color: var(--rt-warn) !important; }
.el-button--danger { background: rgba(255, 107, 94, .12) !important; border-color: rgba(255, 107, 94, .42) !important; color: var(--rt-bad) !important; }
.el-button--danger:hover, .el-button--warning:hover { filter: brightness(1.15); }
.el-button--info { background: transparent !important; border-color: var(--rt-line) !important; color: var(--rt-muted) !important; }
.el-button--info:hover { background: var(--rt-raised) !important; color: var(--rt-text) !important; }
.titlebox .el-button--info { border-color: transparent !important; padding: 3px 7px !important; }
.el-button--text { background: transparent !important; border-color: transparent !important; color: var(--rt-job) !important; padding: 2px 4px !important; }
.el-button.is-disabled, .el-button.is-disabled:hover { opacity: .45; cursor: not-allowed; filter: none; }
.el-button [class^="el-icon-"] + span, .el-button [class*=" el-icon-"] + span { margin-left: 4px !important; }

/* switches, check boxes, radios, sliders, tags */
.el-switch { height: 16px !important; line-height: 16px !important; }
.el-switch__core { width: 30px !important; height: 16px !important; border-radius: 8px !important;
  background: #3a3f68 !important; border-color: #3a3f68 !important; }
.el-switch__core:after { width: 12px !important; height: 12px !important; top: 1px !important; left: 1px !important; background: #c9cbe0 !important; }
.el-switch.is-checked .el-switch__core { background: var(--rt-good) !important; border-color: var(--rt-good) !important; }
.el-switch.is-checked .el-switch__core::after { left: 100% !important; margin-left: -13px !important; background: #fff !important; }
.el-switch__label { color: var(--rt-muted) !important; } .el-switch__label.is-active { color: var(--rt-text) !important; }
.el-switch__label * { font-size: 12px !important; }
.el-checkbox, .el-radio { color: var(--rt-text) !important; font-size: 12px !important; }
.el-checkbox__label, .el-radio__label { font-size: 12px !important; padding-left: 6px !important; }
.el-checkbox__inner, .el-radio__inner { background: var(--rt-deep) !important; border-color: var(--rt-line2) !important; }
.el-checkbox__input.is-checked .el-checkbox__inner, .el-checkbox__input.is-indeterminate .el-checkbox__inner,
.el-radio__input.is-checked .el-radio__inner { background: var(--rt-accent) !important; border-color: var(--rt-accent) !important; }
.el-checkbox__inner::after { border-color: #1a1c30 !important; }
.el-checkbox__input.is-checked + .el-checkbox__label, .el-radio__input.is-checked + .el-radio__label { color: var(--rt-accent) !important; }
.el-slider__runway { height: 4px !important; margin: 10px 0 !important; background: #3a3f68 !important; }
.el-slider__bar { height: 4px !important; background: var(--rt-accent) !important; }
.el-slider__button-wrapper { top: -16px !important; }
.el-slider__button { width: 12px !important; height: 12px !important; border-color: var(--rt-accent) !important; background: var(--rt-bg) !important; }
.el-tag { height: auto !important; line-height: 18px !important; padding: 0 7px !important; font-size: 11px !important; border-radius: 999px !important;
  background: var(--rt-raised) !important; border-color: var(--rt-line2) !important; color: var(--rt-text) !important; }
.el-tag--success { color: var(--rt-good) !important; } .el-tag--danger { color: var(--rt-bad) !important; }

/* tabs */
.el-tabs--border-card { background: transparent !important; border: 1px solid var(--rt-line) !important; border-radius: 8px; box-shadow: none !important; overflow: hidden; }
.el-tabs--border-card > .el-tabs__header { background: var(--rt-deep) !important; border-bottom: 1px solid var(--rt-line) !important; }
.el-tabs__item { height: 28px !important; line-height: 28px !important; padding: 0 10px !important; font-size: 12px !important; color: var(--rt-muted) !important; }
.el-tabs__item:hover { color: var(--rt-text) !important; }
.el-tabs__item.is-active { color: var(--rt-accent) !important; }
.el-tabs--border-card > .el-tabs__header .el-tabs__item { background: transparent !important; border-color: transparent !important; margin: 0 !important; }
.el-tabs--border-card > .el-tabs__header .el-tabs__item.is-active { background: var(--rt-surface) !important; color: var(--rt-accent) !important;
  border-left-color: var(--rt-line) !important; border-right-color: var(--rt-line) !important; }
.el-tabs--border-card > .el-tabs__content { padding: 6px !important; }
.el-tabs__header { margin-bottom: 6px !important; }
.el-tabs--border-card > .el-tabs__header { margin-bottom: 0 !important; }
.el-tabs__nav-wrap::after { height: 1px !important; background: var(--rt-line) !important; }
.el-tabs__active-bar { background: var(--rt-accent) !important; }
.el-tabs__nav-next, .el-tabs__nav-prev { line-height: 28px !important; color: var(--rt-muted) !important; }

/* tables */
.el-table, .el-table__expanded-cell { background: transparent !important; color: var(--rt-text) !important; font-size: 12px !important; }
.el-table tr, .el-table td { background: transparent !important; color: var(--rt-text) !important; }
.el-table th, .el-table th.is-leaf { background: var(--rt-deep) !important; color: var(--rt-muted) !important; font-weight: 600; }
.el-table td, .el-table th { padding: 4px 0 !important; }
.el-table td, .el-table th.is-leaf, .el-table--border td, .el-table--border th { border-color: var(--rt-line) !important; }
.el-table .cell { line-height: 18px !important; padding: 0 6px !important; }
.el-table::before, .el-table--border::after, .el-table--group::after, .el-table__fixed::before, .el-table__fixed-right::before { background: var(--rt-line) !important; }
.el-table--border, .el-table--group { border-color: var(--rt-line) !important; }
html .el-table--enable-row-hover .el-table__body tr:hover > td, .el-table__body tr.current-row > td { background: var(--rt-raised) !important; }
.el-table--striped .el-table__body tr.el-table__row--striped td { background: rgba(255, 255, 255, .025) !important; }
.el-table__empty-text { color: var(--rt-muted) !important; }
.el-pagination { color: var(--rt-muted) !important; padding: 4px 0 !important; }
.el-pagination button, .el-pager li, .el-pagination .btn-prev, .el-pagination .btn-next { background: transparent !important;
  color: var(--rt-muted) !important; min-width: 24px !important; height: 24px !important; line-height: 24px !important; font-size: 12px !important; }
.el-pager li.active { color: var(--rt-accent) !important; }

/* dialogs and pop-ups (drop-downs are appended to body) */
.v-modal { background: #070814 !important; opacity: .62 !important; }
.el-dialog { background: #1e2137 !important; color: var(--rt-text) !important; border: 1px solid var(--rt-line2);
  border-radius: 10px !important; box-shadow: 0 18px 50px rgba(0, 0, 0, .55) !important; min-width: min(640px, 94vw); max-width: 96vw;
  margin-top: 3vh !important; }
.Dialogue-container { height: 92vh !important; }
.el-dialog[style*="width: 60%"], .el-dialog[style*="width: 70%"], .el-dialog[style*="width: 80%"], .el-dialog[style*="width: 85%"],
.el-dialog[style*="width: 90%"], .el-dialog[style*="width: 95%"] { width: 97vw !important; }
.el-dialog__header { padding: 9px 40px 8px 14px !important; border-bottom: 1px solid var(--rt-line); font-size: 13.5px; font-weight: 600; }
.el-dialog--center .el-dialog__header { padding-left: 40px !important; }
.el-dialog__title { font-size: 13.5px !important; font-weight: 600; color: var(--rt-text) !important; line-height: 20px !important; }
.el-dialog__headerbtn { top: 9px !important; right: 12px !important; }
.el-dialog__headerbtn .el-dialog__close { color: var(--rt-muted) !important; }
.el-dialog__headerbtn:hover .el-dialog__close { color: var(--rt-accent) !important; }
.el-dialog__body, .el-dialog--center .el-dialog__body { padding: 10px 12px !important; color: var(--rt-text) !important; font-size: 12.5px !important;
  word-break: normal !important; overflow-wrap: anywhere; }
.el-dialog .el-col > .el-button { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; vertical-align: middle; }
.el-dialog__footer { padding: 6px 12px 10px !important; }
.aboutbox { background: transparent !important; }
.el-message-box { background: #1e2137 !important; border-color: var(--rt-line2) !important; border-radius: 10px !important; }
.el-message-box__title, .el-message-box__message { color: var(--rt-text) !important; font-size: 13px !important; }
.el-select-dropdown, .el-popper, .el-popover, .custom-select-dropdown { background: #1f2239 !important; color: var(--rt-text) !important;
  border: 1px solid var(--rt-line2) !important; border-radius: 8px !important; box-shadow: 0 12px 32px rgba(0, 0, 0, .5) !important; }
.el-select-dropdown, .custom-select-dropdown { padding: 0 !important; }
.el-popper .popper__arrow, .el-popper .popper__arrow::after { display: none !important; }
.el-popper[x-placement^="bottom"] { margin-top: 4px !important; }
.el-popper[x-placement^="top"] { margin-bottom: 4px !important; }
.el-select-dropdown__wrap, .custom-select-dropdown .el-select-dropdown__wrap { padding-bottom: 0 !important; }
.el-select-dropdown .el-scrollbar__view, .custom-select-dropdown .el-scrollbar__view { padding: 0 !important; }
.el-select-dropdown__list, .custom-select-dropdown .el-select-dropdown__list { padding: 4px 0 !important; }
.el-select-dropdown__item, .custom-select-dropdown .el-select-dropdown__item, .el-select-dropdown__item:last-child,
.el-select-dropdown__item:last-of-type, .custom-select-dropdown .el-select-dropdown__item:last-child {
  height: auto !important; margin: 0 !important; padding: 4px 10px !important; line-height: 1.35 !important; font-size: 12px !important; color: var(--rt-text) !important; }
.el-select-dropdown__item.hover, .el-select-dropdown__item:hover { background: var(--rt-raised) !important; }
.el-select-dropdown__item.selected { color: var(--rt-accent) !important; font-weight: 600; }
.el-select-dropdown__item.is-disabled { color: var(--rt-dim) !important; }
.el-select-dropdown__empty { color: var(--rt-muted) !important; font-size: 12px !important; padding: 8px 0 !important; }
.el-popover { padding: 8px 10px !important; font-size: 12px !important; }
.el-popover__title { color: var(--rt-text) !important; font-size: 13px !important; }
.el-tooltip__popper { padding: 6px 9px !important; font-size: 12px !important; line-height: 1.45 !important; max-width: 380px; }
.el-tooltip__popper.is-dark, .el-tooltip__popper.is-light { background: #0f1122 !important; color: var(--rt-text) !important; border: 1px solid var(--rt-line2) !important; }
.el-message { min-width: 0 !important; padding: 7px 14px !important; background: #1f2239 !important; border: 1px solid var(--rt-line2) !important;
  border-radius: 8px !important; box-shadow: 0 10px 30px rgba(0, 0, 0, .45); }
.el-message__content { font-size: 12.5px !important; line-height: 1.35 !important; color: var(--rt-text) !important; }
.el-message--success .el-message__content, .el-message--success .el-message__icon { color: var(--rt-good) !important; }
.el-message--warning .el-message__content, .el-message--warning .el-message__icon { color: var(--rt-warn) !important; }
.el-message--error .el-message__content, .el-message--error .el-message__icon { color: var(--rt-bad) !important; }
.el-alert { padding: 5px 10px !important; border-radius: 6px !important; }
.el-alert__title { font-size: 12px !important; line-height: 16px !important; }
.el-alert--error.is-light { background: rgba(255, 107, 94, .1) !important; color: var(--rt-bad) !important; border: 1px solid rgba(255, 107, 94, .28); }
.el-alert--warning.is-light { background: rgba(255, 196, 92, .1) !important; color: var(--rt-warn) !important; border: 1px solid rgba(255, 196, 92, .28); }
.el-alert--info.is-light { background: var(--rt-surface) !important; color: var(--rt-muted) !important; }
.el-alert--success.is-light { background: rgba(108, 212, 154, .1) !important; color: var(--rt-good) !important; }
.el-loading-mask { background: rgba(26, 28, 48, .72) !important; }
.el-loading-spinner .path { stroke: var(--rt-accent) !important; }
.el-loading-spinner .el-loading-text { color: var(--rt-muted) !important; }
.el-collapse, .el-collapse-item__wrap, .el-collapse-item__header { background: transparent !important; color: var(--rt-text) !important; border-color: var(--rt-line) !important; }
.el-collapse-item__header { height: 30px !important; line-height: 30px !important; font-size: 12.5px !important; }
.el-collapse-item__content { color: var(--rt-text) !important; font-size: 12.5px !important; padding-bottom: 8px !important; }
.el-scrollbar__thumb { background: rgba(150, 154, 186, .32) !important; }
.el-image__error, .el-image__placeholder { background: var(--rt-surface) !important; color: var(--rt-muted) !important; }
.el-badge__content { border: 0 !important; }
`;

    var baseStyle = document.createElement('style');
    baseStyle.id = 'rot-base';
    baseStyle.textContent = BASE_CSS;
    var skinStyle = document.createElement('style');
    skinStyle.id = 'rot-skin';
    skinStyle.textContent = SKIN_CSS;
    var skinOn = true;
    try { skinOn = store.getItem('roTrackerSkin') !== 'aus'; } catch (e) { }

    // After the page's own style sheets, so equal selectors go our way (the page's come in while
    // it loads, after ours).
    function mountStyles() {
        var parent = document.head || document.documentElement;
        if (!parent) return;
        var sheets = document.querySelectorAll('link[rel~="stylesheet"], style:not(#rot-base):not(#rot-skin)');
        var last = sheets[sheets.length - 1];
        var behind = last && (baseStyle.compareDocumentPosition(last) & Node.DOCUMENT_POSITION_FOLLOWING);
        if (baseStyle.parentNode !== parent || skinStyle.parentNode !== parent || behind) {
            parent.appendChild(baseStyle);
            parent.appendChild(skinStyle);
        }
    }

    // The page switches light and dark with <html data-theme>; with the skin its colours are ours.
    var pageTheme = null;
    function theme() {
        var h = document.documentElement;
        if (!h) return;
        var cur = h.getAttribute('data-theme');
        if (skinOn) {
            if (cur !== 'rot') {
                pageTheme = cur;
                h.setAttribute('data-theme', 'rot');
            }
        } else if (cur === 'rot') {
            var v = window.evue;
            h.setAttribute('data-theme', pageTheme || (v && v.settings && v.settings.theme === 'dark' ? 'dark' : 'light'));
        }
    }

    function applySkin() {
        skinStyle.media = skinOn ? 'all' : 'not all';
        if (!document.documentElement) return;
        document.documentElement.classList.toggle('rot-skin', skinOn);
        theme();
        markTabs();
    }

    // A script added before the page's own may run before the document has its <html>.
    function whenRoot(fn) {
        if (document.documentElement) return fn();
        var mo = new MutationObserver(function () {
            if (!document.documentElement) return;
            mo.disconnect();
            fn();
        });
        mo.observe(document, { childList: true });
    }
    whenRoot(function () {
        mountStyles();
        applySkin();
        try { new MutationObserver(theme).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] }); } catch (e) { }
    });

    // The page's Vue instance, as soon as the page creates it: the donation dialog and the
    // welcome popup (an intro with a donation column, opened on every load) are closed in the
    // same moment they would open, before anything is drawn.
    var hooked = null, welcomeAuto = true;
    function hook(v) {
        if (!v || hooked === v || typeof v.$watch !== 'function' || !v.UIPanel) return;
        hooked = v;
        try {
            v.$watch(function () { return this.UIPanel.DonateDialog; }, function (on) {
                if (on) this.UIPanel.DonateDialog = false;
            }, { sync: true });
            v.$watch(function () { return this.UIPanel.UpdateLogDialog; }, function (on) {
                if (!on) return;
                // The first opening is the page's own; in the original look the player may open it
                // again from its header (the donation parts stay hidden).
                if (skinOn || welcomeAuto) this.UIPanel.UpdateLogDialog = false;
                welcomeAuto = false;
            }, { sync: true });
        } catch (e) { }
        try {
            var openUrl = v.OpenUrl;
            if (typeof openUrl === 'function') {
                v.OpenUrl = function (u) {
                    if (DONATE_URL.test(String(u))) return;
                    return openUrl.apply(this, arguments);
                };
            }
        } catch (e) { }
    }
    if (window.evue) {
        hook(window.evue);
    } else {
        try {
            var created;
            Object.defineProperty(window, 'evue', {
                configurable: true, enumerable: true,
                get: function () { return created; },
                set: function (v) { created = v; try { hook(v); } catch (e) { } }
            });
        } catch (e) { }
    }

    // ---------------------------------------------------------------------------------------
    // Hiding the donation parts in the page

    var roles = typeof WeakMap === 'function' ? new WeakMap() : null;
    function handlerText(c) {
        var l = c.$listeners || {}, s = '';
        Object.keys(l).forEach(function (k) {
            (Array.isArray(l[k]) ? l[k] : [l[k]]).forEach(function (f) {
                try { s += k + ':' + String(f && f.fns || f) + '\n'; } catch (e) { }
            });
        });
        return s;
    }
    // What a component of the page is for us, from its event handlers (cached per component).
    function role(c) {
        var r = roles && roles.get(c);
        if (r !== undefined) return r;
        var s = handlerText(c), dialog = c.$options && c.$options.name === 'ElDialog';
        r = DONATE_SRC.test(s) ? (dialog ? 'donate-dialog' : 'donate')
            : /['"]UpdateLogDialog['"]/.test(s) ? (dialog ? 'welcome-dialog' : 'welcome-nav')
                : /['"]AboutDialog['"]/.test(s) && !dialog ? 'about-nav' : '';
        if (roles) roles.set(c, r);
        return r;
    }
    function mark(node, attr, value) {
        if (node && node.nodeType === 1 && node.getAttribute(attr) !== value) node.setAttribute(attr, value);
    }
    // A header button sits alone in a column: the column goes with it.
    function markWithSlot(node, attr, value) {
        mark(node, attr, value);
        var p = node && node.parentElement;
        if (p && p.classList.contains('el-col') && p.children.length === 1) mark(p, attr, value);
    }
    function hide(node) { mark(node, 'data-rot-hide', ''); }

    function scrubVue(root) {
        var stack = [root], n = 0;
        while (stack.length && n++ < 20000) {
            var c = stack.pop();
            var r = role(c);
            if (r === 'donate') markWithSlot(c.$el, 'data-rot-hide', '');
            else if (r === 'donate-dialog') mark(c.$el, 'data-rot-dialog', 'donate');
            else if (r === 'welcome-dialog') mark(c.$el, 'data-rot-dialog', 'welcome');
            else if (r === 'welcome-nav') markWithSlot(c.$el, 'data-rot-nav', 'welcome');
            else if (r === 'about-nav') markWithSlot(c.$el, 'data-rot-nav', 'about');
            var kids = c.$children || [];
            for (var i = 0; i < kids.length; i++) stack.push(kids[i]);
        }
    }

    function scrubDom(v) {
        var nodes = document.querySelectorAll('#App a, #App button, #App .titlebox, body > .el-dialog__wrapper a, body > .el-dialog__wrapper button');
        for (var i = 0; i < nodes.length; i++) {
            var n = nodes[i];
            if (n.hasAttribute('data-rot-hide')) continue;
            if (DONATE_URL.test(n.getAttribute('href') || '') || DONATE_TEXT.test(n.textContent || '')) hide(n.classList.contains('titlebox') ? n : n.closest('.el-button') || n);
        }
        // The donation text in the welcome dialog, and the donors' column of the thanks list.
        var html = v && v.welcomeDonateHtml;
        if (html) {
            var divs = document.querySelectorAll('[data-rot-dialog="welcome"] div');
            for (var j = 0; j < divs.length; j++) if (divs[j].innerHTML === html) hide(divs[j].closest('.el-row') || divs[j]);
        }
        var gold = document.querySelectorAll('.goldbox');
        for (var k = 0; k < gold.length; k++) hide(gold[k].closest('.el-col') || gold[k]);
    }

    function scrub() {
        var v = window.evue;
        if (v && v.$children) {
            hook(v);
            if (v.UIPanel && v.UIPanel.DonateDialog) v.UIPanel.DonateDialog = false;
            try { scrubVue(v); } catch (e) { }
        }
        try { scrubDom(v); } catch (e) { }
    }
    var scrubTimer = 0;
    function scrubSoon() {
        if (!scrubTimer) scrubTimer = setTimeout(function () { scrubTimer = 0; scrub(); }, 150);
    }
    function observe() {
        try { new MutationObserver(scrubSoon).observe(document.body, { childList: true, subtree: true }); } catch (e) { }
        scrub();
    }
    if (document.body) observe();
    else document.addEventListener('DOMContentLoaded', observe);
    document.addEventListener('DOMContentLoaded', mountStyles);

    // ---------------------------------------------------------------------------------------
    // Column tabs in the header, for windows too narrow for all four columns

    var COLS = [L('Werte'), L('Skill'), L('Ausrüstung'), L('Ergebnis')];
    function mainRow() { return document.querySelector('.main-content-row'); }
    function columns() {
        var r = mainRow();
        return r ? Array.prototype.filter.call(r.children, function (c) { return c.classList.contains('el-col'); }) : [];
    }
    function showColumn(i) {
        var r = mainRow(), c = columns()[i];
        if (!r || !c) return;
        var left = r.scrollLeft + c.getBoundingClientRect().left - r.getBoundingClientRect().left - 6;
        r.scrollTo({ left: Math.max(0, left), behavior: 'smooth' });
    }
    function markTabs() {
        var r = mainRow(), tabs = document.getElementById('rot-tabs');
        if (!r || !tabs) return;
        var a = r.getBoundingClientRect();
        columns().forEach(function (c, i) {
            var b = c.getBoundingClientRect();
            var seen = Math.min(b.right, a.right) - Math.max(b.left, a.left);
            if (tabs.children[i]) tabs.children[i].classList.toggle('on', b.width > 0 && seen > b.width * 0.6);
        });
    }
    function tabsInPlace() {
        var host = document.querySelector('.ROCalTitle .el-col-6');
        if (!host) return;
        var tabs = document.getElementById('rot-tabs');
        if (!tabs) {
            tabs = el('div', { id: 'rot-tabs' });
            COLS.forEach(function (name, i) {
                tabs.appendChild(el('button', { type: 'button', title: L('{0} zeigen', name), onclick: function () { showColumn(i); } }, [name]));
            });
        }
        if (tabs.parentNode !== host) host.appendChild(tabs);
        var r = mainRow();
        if (r && !r.__rotScroll) {
            r.__rotScroll = true;
            r.addEventListener('scroll', markTabs, { passive: true });
            window.addEventListener('resize', markTabs);
        }
        markTabs();
    }

    // ---------------------------------------------------------------------------------------

    // The calculator speaks German and English (skill names stay English, as in the game); its
    // default is Chinese. It follows the tracker's language (English for French and Spanish), and
    // a language the player picks in it stays until the tracker's changes. When the bridge comes
    // late (the page was there first), the running page switches.
    var localeDone = false;
    function locale(v) {
        if (localeDone) return;
        localeDone = true;
        try {
            var want = LANG === 'de' ? 'de' : 'en';
            var before = store.getItem('roTrackerLocale') || (store.getItem('uiLocale') ? 'de' : null);
            if (before === want) return;
            setItem.call(store, 'roTrackerLocale', want);
            setItem.call(store, 'uiLocale', want);
            if (v && v.uiLocale !== want) {
                v.uiLocale = want;
                if (v.onChangeUILocale) v.onChangeUILocale(want);
            }
        } catch (e) { }
    }
    locale(window.evue);

    function vm() {
        var v = window.evue;
        return v && v.classlist && v.classlist.length && v.equipspartlist ? v : null;
    }
    function skillsLoaded(v) {
        return v.DefaultDB_Skill && v.DefaultDB_Skill.length > 0;
    }

    // The tracker is for Ragnarok Zero Global: its skill data once, the player may change it back.
    var regionDone = false;
    function region(v) {
        if (regionDone) return;
        regionDone = true;
        try {
            if (v.isZeroMode && v.settings && v.settings.zeroRegion !== 'global' && !store.getItem('roTrackerRegion')) {
                setItem.call(store, 'roTrackerRegion', '1');
                v.pendingZeroRegion = 'global';
                if (v.confirmZeroRegion) v.confirmZeroRegion();
            }
        } catch (e) { }
    }

    function el(tag, attrs, kids) {
        var e = document.createElement(tag);
        if (attrs) Object.keys(attrs).forEach(function (k) {
            if (k === 'style') e.style.cssText = attrs[k];
            else if (k === 'text') e.textContent = attrs[k];
            else if (k.indexOf('on') === 0) e.addEventListener(k.slice(2), attrs[k]);
            else e.setAttribute(k, attrs[k]);
        });
        (kids || []).forEach(function (c) { if (c) e.appendChild(typeof c === 'string' ? document.createTextNode(c) : c); });
        return e;
    }

    function ago(s) {
        if (s == null) return '';
        if (s < 90) return L('gerade eben');
        if (s < 5400) return L('vor {0} Min.', Math.round(s / 60));
        if (s < 129600) return L('vor {0} Std.', Math.round(s / 3600));
        return L('vor {0} Tagen', Math.round(s / 86400));
    }

    function inDb(v, uuid) {
        return !!uuid && v.StoreDB_Equip.some(function (x) { return x.uuid === uuid; });
    }

    // The calculator's place of an item: by its id there ("costume", "shadow" ..), the index the
    // tracker gives where the id is not found.
    function partIndex(v, it) {
        for (var i = 0; i < v.equipspartlist.length; i++) if (v.equipspartlist[i].id === it.slot) return i;
        return it.idx;
    }

    // One item into its slot: the player's own entry with its effects when there is one,
    // else the name alone for the player to fill in.
    function place(v, it) {
        if (inDb(v, it.uuid)) {
            v.onLoadEquipSave(it.uuid);
            if (it.refine != null) {
                if (it.idx === 0 && v.weapon && v.weapon.type && v.weapon.type.id !== 'Empty') v.weapon.refinelevel = it.refine;
                if (it.idx === 1 && v.subweapon) v.subweapon.refinelevel = it.refine;
                if (v.onChangeRefineLevel) v.onChangeRefineLevel();
            }
            return true;
        }
        var at = partIndex(v, it), cur = v.equipspartlist[at];
        v.$set(v.equipspartlist, at, { id: cur.id, label: cur.label, equipname: it.shown, effectlist: [], targetId: null, targetName: null });
        return false;
    }

    function apply(p) {
        var v = vm();
        if (!v || !p) return false;
        var other = T.lastName !== p.name;
        T.lastName = p.name;
        if (p.classid && v.classlist.some(function (c) { return c.id === p.classid; }) && v.status.classid !== p.classid) {
            v.status.classid = p.classid;
            v.onChangeClass();
        }
        if (p.base) v.status.Level = p.base;
        if (p.job) v.status.JOBLevel = p.job;
        if (p.stats) STATS.forEach(function (k) { if (p.stats[k]) v.status[k] = p.stats[k][0]; });
        if (v.onStatusChange) v.onStatusChange();
        if (p.equip) {
            // The ten slots of the equipment window as they are in the game; cards, costumes
            // and the rest are not shown there and stay, unless another character comes in.
            for (var i = 0; i < 10; i++) v.onClearEquipPart(i);
            if (other) for (var j = 10; j < v.equipspartlist.length; j++) {
                var id = v.equipspartlist[j].id;
                if (id !== 'other' && id !== 'other2') v.onClearEquipPart(j);
            }
            p.equip.forEach(function (it) {
                try { place(v, it); } catch (e) { T.note = L('Ein Teil ließ sich nicht übernehmen: {0}', it.shown); }
            });
            v.CombineEquipsAttribute();
        }
        if (p.special) {
            // The second tab: all costumes into the calculator's costume place, all shadow gear
            // into its shadow place (one each).
            ['shadow', 'costume'].forEach(function (id) { v.onClearEquipPart(partIndex(v, { slot: id, idx: -1 })); });
            p.special.forEach(function (it) {
                try { place(v, it); } catch (e) { T.note = L('Ein Teil ließ sich nicht übernehmen: {0}', it.shown); }
            });
            v.CombineEquipsAttribute();
        }
        if (v.status.classid) v.ComputConsumAndOption();
        render();
        return true;
    }

    // Apply once the calculator has loaded its data (classes, skills).
    var waitSince = 0, scrubbedAt = 0;
    function tick() {
        if (document.title !== TITLE) document.title = TITLE;
        mountStyles();
        var now = Date.now();
        if (now - scrubbedAt > 2000) {
            scrubbedAt = now;
            scrub();
        }
        var v = vm();
        if (!v) return;
        if (!document.getElementById('ro-tracker')) build();
        tabsInPlace();
        locale(v);
        region(v);
        var p = T.payload;
        if (p && p.seq > T.applied) {
            waitSince = waitSince || Date.now();
            if (skillsLoaded(v) || Date.now() - waitSince > 15000) {
                // Once per request, also when the calculator stumbles over something.
                try { apply(p); } catch (e) { T.note = L('Übernehmen unvollständig: {0}', e.message); render(); }
                T.applied = p.seq;
                waitSince = 0;
            }
        }
        refreshTotals();
    }

    var box, body, open = true;
    try { open = store.getItem('roTrackerPanel') !== 'zu'; } catch (e) { }
    function build() {
        box = el('div', { id: 'ro-tracker' });
        var head = el('div', {
            class: 'rt-head', title: L('Ein- und ausklappen'),
            onclick: function () {
                open = !open;
                try { setItem.call(store, 'roTrackerPanel', open ? 'auf' : 'zu'); } catch (e) { }
                render();
            }
        }, [el('span', { class: 'rt-dot' }), el('span', { id: 'ro-tracker-title', class: 'rt-title' }), el('span', { id: 'ro-tracker-fold', class: 'rt-fold' })]);
        body = el('div', { class: 'rt-body' });
        box.appendChild(head);
        box.appendChild(body);
        document.body.appendChild(box);
        render();
    }

    function button(text, fn, primary) {
        return el('button', { type: 'button', class: 'rt-btn' + (primary ? ' pri' : ''), onclick: fn }, [text]);
    }

    function small(text, tone) {
        return el('div', { class: 'rt-small' + (tone ? ' ' + tone : '') }, [text]);
    }

    var totalsEl = null;
    function refreshTotals() {
        var v = vm(), p = T.payload;
        if (!totalsEl || !v || !p || !p.stats || T.lastName !== p.name) return;
        var diff = STATS.filter(function (k) {
            var s = p.stats[k];
            return s && v.status_total && Number(v.status_total[k]) !== s[0] + s[1];
        });
        totalsEl.textContent = diff.length
            ? L('Im Rechner anders als im Spiel: {0} (Job-Bonus, Teile ohne Werte, Buffs)', diff.map(function (k) { return k + ' ' + v.status_total[k]; }).join(', '))
            : L('Stat-Summen wie im Spiel.');
        totalsEl.className = 'rt-small ' + (diff.length ? 'warn' : 'good');
    }

    function render() {
        if (!box) return;
        var v = vm(), p = T.payload;
        box.classList.toggle('zu', !open);
        document.getElementById('ro-tracker-fold').textContent = open ? '▾' : '▸';
        var title = document.getElementById('ro-tracker-title');
        title.textContent = 'Grindwatch';
        if (!open && p) title.appendChild(el('span', {}, [' · ' + p.name]));
        body.style.display = open ? '' : 'none';
        body.innerHTML = '';
        totalsEl = null;
        if (T.note) body.appendChild(small(T.note, 'good'));
        if (!p) {
            body.appendChild(small(L('Im Tracker bei einem Charakter auf „Im Rechner öffnen“ klicken.')));
        } else {
            body.appendChild(el('div', { class: 'rt-name' }, [p.name, el('span', {}, [(p.base ? ' Lv ' + p.base : '') + (p.job ? ' / Job ' + p.job : '')])]));
            var cls = v && v.classlist.filter(function (c) { return c.id === p.classid; })[0];
            if (cls) {
                body.appendChild(small(v.classLabel ? v.classLabel(cls) : cls.label));
            } else {
                body.appendChild(small(L('Klasse oben links im Rechner wählen, der Tracker merkt sie sich für {0}.', p.name), 'warn'));
            }
            if (v && T.lastName === p.name && v.status.classid && v.status.classid !== p.classid && p.classid) {
                body.appendChild(el('div', { class: 'rt-btns' }, [button(L('Diese Klasse für {0} merken', p.name), function () { T.keepClass = v.status.classid; render(); })]));
            }
            // What the tracker has not read yet: the player opens it once in the game, the
            // character then goes in by itself.
            var need = [];
            if (!p.stats) need.push(L('Statusfenster (Alt+A)'));
            if (!p.equip) need.push(L('Ausrüstungsfenster (Alt+Q)'));
            if (need.length) {
                body.appendChild(el('div', { class: 'rt-need' }, [
                    el('b', {}, [L('Im Spiel bei {0} einmal öffnen:', p.name)]),
                    el('div', {}, [need.length > 1 ? L('{0} und {1}', need[0], need[1]) : need[0]]),
                    small(need.length > 1 ? L('Sobald beides gelesen ist, übernimmt der Rechner den Char von selbst.') : L('Sobald es gelesen ist, übernimmt der Rechner den Char von selbst.'))
                ]));
            }
            if (p.stats) {
                body.appendChild(el('div', { class: 'rt-stats' }, STATS.map(function (k) {
                    var s = p.stats[k];
                    return el('div', { class: 'rt-stat' }, [el('b', {}, [k]), el('span', {}, [s ? String(s[0]) : '?', s && s[1] ? el('i', {}, ['+' + s[1]]) : null])]);
                })));
                body.appendChild(small(L('Stats aus dem Spiel, {0}', ago(p.statsAge))));
                totalsEl = el('div', { class: 'rt-small' });
                body.appendChild(totalsEl);
            }
            if (p.equip) {
                body.appendChild(el('div', { class: 'rt-sec' }, [L('Ausrüstung'), el('span', {}, [ago(p.equipAge)])]));
                var missing = 0;
                p.equip.forEach(function (it) {
                    var known = v && inDb(v, it.uuid);
                    if (!known) missing++;
                    body.appendChild(el('div', { class: 'rt-eq' }, [
                        el('span', {}, [it.label]),
                        el('span', { title: it.shown }, [it.shown]),
                        el('span', { class: known ? 'ok' : 'no' }, [known ? L('mit Werten') : L('ohne Werte')])
                    ]));
                });
                if (missing) body.appendChild(el('div', { class: 'rt-small', style: 'margin-top:3px' }, [L('„Ohne Werte“: im Rechner beim Teil die Effekte eintragen und speichern, dann erkennt der Tracker es beim nächsten Mal. Karten sieht der Tracker nicht.')]));
            }
            if (p.special && p.special.length) {
                body.appendChild(el('div', { class: 'rt-sec' }, [L('Kostüme und Schatten'), el('span', {}, [ago(p.specialAge)])]));
                p.special.forEach(function (it) {
                    var known = v && inDb(v, it.uuid);
                    body.appendChild(el('div', { class: 'rt-eq' }, [
                        el('span', {}, [it.label]),
                        el('span', { title: it.shown }, [it.shown]),
                        el('span', { class: known ? 'ok' : 'no' }, [known ? L('mit Werten') : L('ohne Werte')])
                    ]));
                });
            } else if (p.equip) {
                body.appendChild(small(L('Kostüme und Schattenausrüstung: im Ausrüstungsfenster einmal den Reiter „Special Eq…“ öffnen.')));
            }
        }
        var btns = el('div', { class: 'rt-btns' });
        if (p) btns.appendChild(button(L('Charakter übernehmen'), function () {
            try { apply(T.payload); } catch (e) { T.note = L('Übernehmen unvollständig: {0}', e.message); render(); }
        }, true));
        if (v) {
            btns.appendChild(button(L('Wunschsets'), function () { v.onOpenAllSet(); }));
            btns.appendChild(button(L('Set speichern'), function () { v.onOpenAllSetSave(); }));
        }
        if (btns.children.length) body.appendChild(btns);
        if (p && p.seen && p.seen.length) {
            var list = el('div', { class: 'rt-seen', style: 'display:none;margin-top:3px' });
            p.seen.forEach(function (it) {
                list.appendChild(el('div', {
                    title: L('In den Slot {0} legen', it.label),
                    onclick: function () {
                        var w = vm();
                        if (!w) return;
                        try { place(w, it); w.CombineEquipsAttribute(); if (w.status.classid) w.ComputConsumAndOption(); } catch (e) { T.note = L('Das Teil ließ sich nicht übernehmen.'); render(); }
                    }
                }, [el('span', { style: 'color:var(--rt-muted)' }, [it.label + ': ']), it.shown]));
            });
            var more = el('div', {
                class: 'rt-link',
                onclick: function () {
                    var shut = list.style.display === 'none';
                    list.style.display = shut ? '' : 'none';
                    more.textContent = L('Im Spiel gesehene Teile (für Wunschsets)') + ' ' + (shut ? '▾' : '▸');
                }
            }, [L('Im Spiel gesehene Teile (für Wunschsets)') + ' ▸']);
            body.appendChild(more);
            body.appendChild(list);
        }
        // The credit to the calculator's author; the page's own footer is hidden by the skin.
        body.appendChild(el('div', { class: 'rt-foot' }, [
            el('span', {}, ['Landgris RO Calculator © Landgris, GPL-3.0']),
            el('a', { href: SOURCE_URL, target: '_blank', rel: 'noopener' }, [L('Quelltext')]),
            el('a', { href: LICENSE_URL, target: '_blank', rel: 'noopener' }, [L('Lizenz')]),
            el('u', {
                class: 'rt-skin', title: skinOn ? L('Den Rechner so zeigen, wie er auf seiner Website aussieht') : L('Die kompakte dunkle Ansicht des Trackers'),
                onclick: function () {
                    skinOn = !skinOn;
                    try { setItem.call(store, 'roTrackerSkin', skinOn ? 'an' : 'aus'); } catch (e) { }
                    applySkin();
                    render();
                }
            }, [skinOn ? L('Originalansicht') : L('Kompaktansicht')])
        ]));
        refreshTotals();
    }

    // Called by the tracker.
    T.receive = function (p) {
        T.payload = p;
        render();
        tick();
        return T.state();
    };
    T.state = function () {
        var v = vm();
        var s = {
            v: T.v, ready: !!(v && skillsLoaded(v)), applied: T.applied, have: T.payload ? T.payload.seq : 0, name: T.lastName, dirty: T.dirty,
            equips: v && v.StoreDB_Equip ? v.StoreDB_Equip.length : null,
            classid: v ? v.status.classid || null : null, job: v ? Number(v.status.JOBLevel) || null : null,
            keepClass: T.keepClass, url: location.href
        };
        T.keepClass = null;
        return JSON.stringify(s);
    };
    T.storage = function () {
        var out = {};
        for (var i = 0; i < store.length; i++) {
            var k = store.key(i);
            if (KEYS.test(k)) out[k] = store.getItem(k);
        }
        return JSON.stringify(out);
    };
    T.equipDb = function () {
        var v = vm();
        if (!v) return '[]';
        return JSON.stringify(v.StoreDB_Equip.map(function (x) {
            return { uuid: x.uuid, part: x.equip && x.equip.id || '', name: x.equip && x.equip.equipname || '' };
        }));
    };

    setInterval(tick, 500);
    if (document.readyState !== 'loading') tick();
    else document.addEventListener('DOMContentLoaded', tick);
})();
