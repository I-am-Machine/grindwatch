// Grindwatch bridge for the Landgris RO Calculator.
//
// The tracker opens the calculator's own website (https://landgris.github.io/ROCalculator/) in a
// browser window of its own and adds this script to the page through the browser's DevTools
// protocol, before the page's scripts run. It never touches the game. It:
//  - shows a small panel with what the tracker read for a character (level, stats, equipment)
//    and puts that into the calculator on request ("Charakter übernehmen"),
//  - counts changes to the calculator's own storage (equipment list, saved sets), so the
//    tracker can keep a copy of it in its data folder,
//  - restores that copy into an empty profile (a new PC, a deleted browser profile).
// The calculator itself is unchanged: everything goes through its Vue instance (`evue`) and the
// same methods its buttons call.
(function () {
    'use strict';
    if (window.top !== window || window.__roTracker) return;
    if (location.pathname.indexOf('/ROCalculator') !== 0 && !/[?&]rotracker\b/.test(location.search)) return;

    var KEYS = /^(StoreDB_|roCalcSettings$|uiLocale$|consumableBookmarks$)/;
    var TITLE = 'Landgris Rechner (Grindwatch)';
    var STATS = ['STR', 'AGI', 'VIT', 'INT', 'DEX', 'LUK'];
    var T = window.__roTracker = { v: 1, payload: null, applied: 0, dirty: 0, lastName: null, keepClass: null, note: '' };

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
            T.note = 'Gespeicherte Sets und Ausrüstung aus dem Tracker wiederhergestellt.';
            // The page read its storage already: once more, now with the copy.
            if (window.evue) location.reload();
        }
    } catch (e) { }

    // The calculator speaks German too (skill names stay English, as in the game); its default is
    // Chinese. When the bridge comes late (the page was there first), the running page switches.
    var localeDone = false;
    function locale(v) {
        if (localeDone) return;
        localeDone = true;
        try {
            if (store.getItem('uiLocale')) return;
            setItem.call(store, 'uiLocale', 'de');
            if (v && v.uiLocale !== 'de') {
                v.uiLocale = 'de';
                if (v.onChangeUILocale) v.onChangeUILocale('de');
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
        if (s < 90) return 'gerade eben';
        if (s < 5400) return 'vor ' + Math.round(s / 60) + ' Min.';
        if (s < 129600) return 'vor ' + Math.round(s / 3600) + ' Std.';
        return 'vor ' + Math.round(s / 86400) + ' Tagen';
    }

    function inDb(v, uuid) {
        return !!uuid && v.StoreDB_Equip.some(function (x) { return x.uuid === uuid; });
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
        var cur = v.equipspartlist[it.idx];
        v.$set(v.equipspartlist, it.idx, { id: cur.id, label: cur.label, equipname: it.shown, effectlist: [], targetId: null, targetName: null });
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
                try { place(v, it); } catch (e) { T.note = 'Ein Teil ließ sich nicht übernehmen: ' + it.shown; }
            });
            v.CombineEquipsAttribute();
        }
        if (v.status.classid) v.ComputConsumAndOption();
        render();
        return true;
    }

    // Apply once the calculator has loaded its data (classes, skills).
    var waitSince = 0;
    function tick() {
        var v = vm();
        if (document.title !== TITLE) document.title = TITLE;
        if (!v) return;
        if (!document.getElementById('ro-tracker')) build();
        locale(v);
        region(v);
        var p = T.payload;
        if (p && p.seq > T.applied) {
            waitSince = waitSince || Date.now();
            if (skillsLoaded(v) || Date.now() - waitSince > 15000) {
                // Once per request, also when the calculator stumbles over something.
                try { apply(p); } catch (e) { T.note = 'Übernehmen unvollständig: ' + e.message; render(); }
                T.applied = p.seq;
                waitSince = 0;
            }
        }
        refreshTotals();
    }

    var box, body, open = true;
    try { open = store.getItem('roTrackerPanel') !== 'zu'; } catch (e) { }
    function build() {
        var css = 'position:fixed;right:12px;bottom:12px;z-index:1500;width:330px;max-height:70vh;overflow:auto;' +
            'background:#1d2230;color:#e8eaf0;font:13px/1.45 Segoe UI,Arial,sans-serif;border-radius:10px;' +
            'box-shadow:0 6px 24px rgba(0,0,0,.35);border:1px solid #2f3647';
        box = el('div', { id: 'ro-tracker', style: css });
        var head = el('div', {
            style: 'padding:8px 12px;cursor:pointer;font-weight:600;display:flex;justify-content:space-between;align-items:center',
            onclick: function () {
                open = !open;
                try { setItem.call(store, 'roTrackerPanel', open ? 'auf' : 'zu'); } catch (e) { }
                render();
            }
        }, [el('span', { id: 'ro-tracker-title', text: 'Grindwatch' }), el('span', { id: 'ro-tracker-fold', style: 'color:#9aa3b5' })]);
        body = el('div', { style: 'padding:0 12px 10px' });
        box.appendChild(head);
        box.appendChild(body);
        document.body.appendChild(box);
        render();
    }

    function button(text, fn, primary) {
        return el('button', {
            style: 'margin:6px 6px 0 0;padding:4px 10px;border-radius:6px;cursor:pointer;font:inherit;' +
                (primary ? 'background:#ffad21;color:#1d2230;border:0;font-weight:600' : 'background:#2a3142;color:#e8eaf0;border:1px solid #3a4256'),
            onclick: fn
        }, [text]);
    }

    function muted(text) {
        return el('div', { style: 'color:#9aa3b5;font-size:12px' }, [text]);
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
            ? 'Im Rechner anders als im Spiel: ' + diff.map(function (k) { return k + ' ' + v.status_total[k]; }).join(', ') + ' (Job-Bonus, Teile ohne Werte, Buffs)'
            : 'Stat-Summen wie im Spiel.';
        totalsEl.style.color = diff.length ? '#ffc861' : '#7bd88f';
    }

    function render() {
        if (!box) return;
        document.getElementById('ro-tracker-fold').textContent = open ? '▾' : '▸';
        document.getElementById('ro-tracker-title').textContent = 'Grindwatch' + (!open && T.payload ? ': ' + T.payload.name : '');
        body.style.display = open ? '' : 'none';
        body.innerHTML = '';
        totalsEl = null;
        var v = vm(), p = T.payload;
        if (T.note) body.appendChild(el('div', { style: 'color:#7bd88f;font-size:12px;margin-bottom:4px' }, [T.note]));
        if (!p) {
            body.appendChild(muted('Im Tracker bei einem Charakter auf „Im Rechner öffnen“ klicken.'));
        } else {
            var line = p.name + (p.base ? ' · Lv ' + p.base : '') + (p.job ? ' / Job ' + p.job : '');
            body.appendChild(el('div', { style: 'font-weight:600;font-size:14px' }, [line]));
            var cls = v && v.classlist.filter(function (c) { return c.id === p.classid; })[0];
            if (cls) {
                body.appendChild(muted('Klasse: ' + (v.classLabel ? v.classLabel(cls) : cls.label)));
            } else {
                body.appendChild(el('div', { style: 'color:#ffc861;font-size:12px' }, ['Klasse oben links im Rechner wählen, der Tracker merkt sie sich für ' + p.name + '.']));
            }
            if (v && T.lastName === p.name && v.status.classid && v.status.classid !== p.classid && p.classid) {
                body.appendChild(button('Diese Klasse für ' + p.name + ' merken', function () { T.keepClass = v.status.classid; render(); }));
            }
            if (p.stats) {
                body.appendChild(el('div', { style: 'margin-top:6px' }, [
                    STATS.map(function (k) { var s = p.stats[k]; return s ? k + ' ' + s[0] + (s[1] ? '+' + s[1] : '') : k + ' ?'; }).join('  ')
                ]));
                body.appendChild(muted('Stats aus dem Spiel, ' + ago(p.statsAge)));
                totalsEl = el('div', { style: 'font-size:12px' });
                body.appendChild(totalsEl);
            } else {
                body.appendChild(el('div', { style: 'color:#ffc861;font-size:12px;margin-top:6px' }, ['Für die Stats im Spiel einmal Alt+A öffnen.']));
            }
            if (p.equip) {
                body.appendChild(el('div', { style: 'margin-top:6px;font-weight:600' }, ['Ausrüstung ', el('span', { style: 'font-weight:400;color:#9aa3b5;font-size:12px' }, [ago(p.equipAge)])]));
                var missing = 0;
                p.equip.forEach(function (it) {
                    var known = v && inDb(v, it.uuid);
                    if (!known) missing++;
                    body.appendChild(el('div', { style: 'display:flex;gap:6px;font-size:12px' }, [
                        el('span', { style: 'color:#9aa3b5;min-width:84px' }, [it.label]),
                        el('span', { style: 'flex:1' }, [it.shown]),
                        el('span', { style: 'color:' + (known ? '#7bd88f' : '#ffc861') }, [known ? 'mit Werten' : 'ohne Werte'])
                    ]));
                });
                if (missing) body.appendChild(muted('„Ohne Werte“: im Rechner beim Teil die Effekte eintragen und speichern, dann erkennt der Tracker es beim nächsten Mal. Karten sieht der Tracker nicht.'));
            } else {
                body.appendChild(el('div', { style: 'color:#ffc861;font-size:12px;margin-top:6px' }, ['Für die Ausrüstung im Spiel einmal Alt+Q öffnen.']));
            }
            body.appendChild(button('Charakter übernehmen', function () {
                try { apply(T.payload); } catch (e) { T.note = 'Übernehmen unvollständig: ' + e.message; render(); }
            }, true));
        }
        if (v) {
            body.appendChild(button('Wunschsets', function () { v.onOpenAllSet(); }));
            body.appendChild(button('Set speichern', function () { v.onOpenAllSetSave(); }));
        }
        if (p && p.seen && p.seen.length) {
            var list = el('div', { style: 'display:none;margin-top:4px' });
            p.seen.forEach(function (it) {
                list.appendChild(el('div', {
                    style: 'font-size:12px;cursor:pointer;padding:1px 0', title: 'In den Slot ' + it.label + ' legen',
                    onclick: function () {
                        var w = vm();
                        if (!w) return;
                        try { place(w, it); w.CombineEquipsAttribute(); if (w.status.classid) w.ComputConsumAndOption(); } catch (e) { T.note = 'Das Teil ließ sich nicht übernehmen.'; render(); }
                    }
                }, [el('span', { style: 'color:#9aa3b5' }, [it.label + ': ']), it.shown]));
            });
            body.appendChild(el('div', {
                style: 'margin-top:8px;cursor:pointer;color:#8ab4ff;font-size:12px',
                onclick: function () { list.style.display = list.style.display === 'none' ? '' : 'none'; }
            }, ['Im Spiel gesehene Teile (für Wunschsets) ▸']));
            body.appendChild(list);
        }
        body.appendChild(el('div', { style: 'margin-top:8px;color:#9aa3b5;font-size:11px' }, [
            'Landgris RO Calculator, GPL-3.0: ',
            el('a', { href: 'https://github.com/Landgris/ROCalculator', target: '_blank', style: 'color:#8ab4ff' }, ['Quelltext'])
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
