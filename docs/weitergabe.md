# Grindwatch market feed for other sites

*Kurz auf Deutsch:* So bekommen andere Seiten (zuerst einh-guild.de) die Marktdaten des Grindwatch-Marktservers. Der Server schickt jedes Angebot, sobald er es gespeichert hat, signiert an die Adresse der Seite. Eingerichtet wird das auf dem Server-PC in `markt-weitergabe.json` (siehe `docs/marktserver.md`, „Weitergabe an andere Seiten“). Diese Beschreibung ist für die Entwickler der Seite und deshalb auf Englisch.

---

Grindwatch is a tracker for Ragnarok Zero Global. Its players' trackers read the vending shops, buying stores and the Shop Search they open in the game and send every row to one market server. This feed sends that market to your site: **every offer the server stores, every change to one and every removal is pushed to your endpoint within about a second**, signed with a secret only you and the server know.

Format version: **schema 1** (Grindwatch 1.3.204 and later).

## How it works

- **Push, in order.** The server `POST`s JSON batches to one URL of yours (for einh-guild.de: `https://einh-guild.de/market-api/ingest.php`). A batch holds up to 500 changes, oldest first. A new batch goes out as soon as new data is stored (usually seconds after a player opened a store), and at most one request per second while there is nothing else waiting.
- **Nothing is lost.** The server keeps a log of every change in its own database and remembers how far your site has confirmed it. It only moves on once you answered `{"ok": true}`. If your site is down, returns an error or times out (20 s), the same changes are sent again: after 10 s, then 20 s, 40 s … at most every 5 minutes, until you accept them. Restarts of the server PC (a few seconds for every Grindwatch release) do not lose or skip anything.
- **Full history at the start.** The first time your site is connected it gets every offer the server holds (since 14 October 2026), in batches back to back, then the live changes.
- **At-least-once.** A batch can arrive twice (for example when your answer got lost on the way). Every offer has a stable `id` and the number of its latest change `seq`. Store one row per `id` and only replace it with a higher `seq`. Then duplicates and late batches are harmless.

## Request

```
POST /market-api/ingest.php HTTP/1.1
Content-Type: application/json
User-Agent: Grindwatch
X-Grindwatch-Timestamp: 1760781234
X-Grindwatch-Signature: sha256=3f2a…(64 hex digits)
X-Grindwatch-Delivery: 1205-1704

{"schema":1,"source":"grindwatch","client":"1.3.204","delivery":"1205-1704","sent_at":1760781234,"offers":[…],"removed":[…],"more":false}
```

| Header | Meaning |
|---|---|
| `X-Grindwatch-Timestamp` | Time of sending, Unix seconds (UTC). |
| `X-Grindwatch-Signature` | `sha256=` + hex HMAC-SHA256 of `<timestamp>.<body>` with the shared secret as key. In PHP: `'sha256=' . hash_hmac('sha256', $timestamp . '.' . $body, $secret)`. |
| `X-Grindwatch-Delivery` | Numbers of the first and last change in the batch (also `delivery` in the body), for your logs. |

**Check every request:** the timestamp must be within 5 minutes of your clock, and the signature must match. Compare with `hash_equals`, never with `==`. Use the raw body exactly as received (`php://input`), not re-encoded JSON. Refuse everything else with 401. The secret itself is never sent. It is 64 hex characters. The Grindwatch server operator gives it to you once, over a private channel, and you keep it out of your code repository (environment variable or a config file outside the web root).

## Response

| Your answer | What the server does |
|---|---|
| `2xx` with JSON `{"ok": true, …}` | The batch counts as stored; the next one follows. Answer this **only after** the batch is committed to your storage. |
| `413` | Sends smaller batches (half the size, down to 1 offer). |
| `429` with `Retry-After: <seconds>` | Waits that long. |
| anything else (`401`, `5xx`, a `200` without `"ok": true`, a timeout, a redirect) | Sends the same changes again later (10 s, doubling up to 5 min). If your JSON has an `"error"` text, the operator sees it in the Grindwatch window. |

Redirects are not followed, and only `https://` addresses are accepted.

## Body

| Field | Type | Meaning |
|---|---|---|
| `schema` | int | `1`. Refuse (400) what you do not know. |
| `source` | string | `"grindwatch"` |
| `client` | string | Grindwatch version of the server. |
| `delivery` | string | `"<first>-<last>"` change numbers. |
| `sent_at` | int | Unix seconds, same as the header. |
| `offers` | array | Offers new or changed, see below. |
| `removed` | array | `{"id": 123, "seq": 1706}`: offers removed (merged into another one, or taken out as misread). Delete your row of that `id` if its `seq` is lower. |
| `more` | bool | More changes are waiting and follow right away (during the first full sync). |

### Offer

One offer is **one sighting of one piece in one store within one clock hour**: a row of a vending shop or buying store, or a hit of the in-game Shop Search. The same store seen again in a later hour is a new offer (that is your price history). Prices are **asking prices**, not completed sales.

| Field | Type | Meaning |
|---|---|---|
| `id` | int | Stable id of the offer. Your primary key. |
| `seq` | int | Number of its latest change. Keep the state with the highest `seq`. |
| `item` | string | Name as the game shows it (English client), refine and maker included: `"Elunium"`, `"+7 Blade"`, `"+8 Selling`Man's Gladius"`. |
| `base_item` | string | The game item: `"Blade"`, `"Gladius"`. |
| `item_id` | int or null | Client item id of `base_item` (from `iteminfo_enUS.lub`), **only when the name stands for exactly one id**; `null` otherwise. |
| `item_ids` | int[] | Every client id with that name, smallest first. Several for weapons that exist with other slot counts (`Blade`: 1107, 500085, 500099): the store does not tell which one it is. Empty if the name is unknown to the client table. |
| `refine` | int | `0`–`20`. |
| `crafted` | object or null | `{"maker": "Selling`Man", "stars": "Very Strong" or null, "element": "Fire" or null}` for forged/brewed items. |
| `kind` | string | `"vending"` (a player sells) or `"buying"` (a buying store, a player buys). |
| `price` | int | Zeny per piece. |
| `amount` | int or null | Pieces offered, or wanted (buying stores); `null` if not read. |
| `merchant` | string or null | Character running the store. `null` for a Shop Search hit not matched to an opened store. |
| `shop` | string or null | Title on the store's sign, if known (from the Shop Search). |
| `map` | string or null | Full English map name, `"Prontera Market Street"`. `null` for Shop Search hits. |
| `map_code` | string or null | Map code for `/navi`, `"prt_mk_g1"`, if there is exactly one. |
| `x`, `y` | int or null | Cell where the **reading character** stood when the store was read. That is near the stall, not exactly on it, and several stores can share it. |
| `navi` | string or null | Ready-made `"/navi prt_mk_g1 152/87"`. |
| `server` | string | Game server label, `""` for the default. |
| `source` | string | `"store"` (read in the opened store), `"search"` (Shop Search hit: shop title and price, no merchant, map or place), `"search+store"` (a search hit matched to the opened store). |
| `seen_at` | int | When the store was read, Unix seconds (UTC). |
| `cards` | string[] | Cards in the piece. |
| `affixes` | string[] | Random options and enchantments of the piece, in English as the client names them: `"ATK +10"`, `"Fighting Spirit Lv.3"`. |
| `enchants` | string[] or null | Which of `affixes` are enchantments (the end of the list). `null` = not known. |
| `slots` | string[] or null | The slots under the item window in their places, if read: an enchantment's name, `"-"` for an empty slot, `"*"` for something else. |

An offer can change after it was first sent. Typical cases: the piece's item window is read a moment later (options added), the place under the minimap is read, the Shop Search finds the store's sign (`shop`, `source`), or the amount grows as more windows are opened. It then comes again with the same `id` and a higher `seq`. When a Shop Search hit and an opened store turn out to be the same, the hit comes in `removed` and the store's offer comes again with the `shop` title.

**Not included**, on purpose: which character read the store and which tracker sent it. Grindwatch never stores IP addresses.

### Example

```json
{
  "schema": 1, "source": "grindwatch", "client": "1.3.204",
  "delivery": "1704-1706", "sent_at": 1760781234, "more": false,
  "offers": [
    {"id": 4821, "seq": 1704, "item": "Elunium", "base_item": "Elunium", "item_id": 985, "item_ids": [985],
     "refine": 0, "crafted": null, "kind": "vending", "price": 31000, "amount": 12,
     "merchant": "Petrov", "shop": "Cheap Ores", "map": "Prontera Market Street", "map_code": "prt_mk_g1",
     "x": 152, "y": 87, "navi": "/navi prt_mk_g1 152/87", "server": "", "source": "search+store",
     "seen_at": 1760781201, "cards": [], "affixes": [], "enchants": null, "slots": null},
    {"id": 4822, "seq": 1705, "item": "+7 Blade", "base_item": "Blade", "item_id": null, "item_ids": [1107, 500085, 500099],
     "refine": 7, "crafted": null, "kind": "vending", "price": 2500000, "amount": 1,
     "merchant": "Petrov", "shop": null, "map": "Prontera Market Street", "map_code": "prt_mk_g1",
     "x": 152, "y": 87, "navi": "/navi prt_mk_g1 152/87", "server": "", "source": "store",
     "seen_at": 1760781203, "cards": ["Andre Card"], "affixes": ["ATK +10", "Fighting Spirit Lv.3"],
     "enchants": ["Fighting Spirit Lv.3"], "slots": ["-", "-", "-", "Fighting Spirit Lv.3"]}
  ],
  "removed": [{"id": 4790, "seq": 1706}]
}
```

## Example receiver (PHP 7.4+, MySQL/MariaDB)

```sql
CREATE TABLE gw_offers (
  id          BIGINT PRIMARY KEY,
  seq         BIGINT NOT NULL,
  item        VARCHAR(160) NOT NULL,
  base_item   VARCHAR(120) NOT NULL,
  item_id     INT NULL,
  refine      TINYINT UNSIGNED NOT NULL,
  kind        VARCHAR(8) NOT NULL,
  price       BIGINT UNSIGNED NOT NULL,
  amount      INT UNSIGNED NULL,
  merchant    VARCHAR(32) NULL,
  shop        VARCHAR(96) NULL,
  map         VARCHAR(96) NULL,
  map_code    VARCHAR(32) NULL,
  x           SMALLINT UNSIGNED NULL,
  y           SMALLINT UNSIGNED NULL,
  server      VARCHAR(32) NOT NULL,
  source      VARCHAR(16) NOT NULL,
  seen_at     INT UNSIGNED NOT NULL,
  offer_json  TEXT NOT NULL,
  received_at INT UNSIGNED NOT NULL,
  KEY by_item (item_id, seen_at),
  KEY by_base (base_item, seen_at),
  KEY by_seen (seen_at)
) DEFAULT CHARSET = utf8mb4;
```

```php
<?php
// ingest.php: receiver of the Grindwatch market feed, schema 1 (docs/weitergabe.md).
declare(strict_types=1);

const MAX_BODY = 8 * 1024 * 1024;   // a full batch of 500 offers is about 300 KB
const MAX_SKEW = 300;               // seconds between the sender's clock and ours

header('Content-Type: application/json; charset=utf-8');
header('Cache-Control: no-store');

function reply(int $status, array $data): void
{
    http_response_code($status);
    echo json_encode($data);
    exit;
}

if (($_SERVER['REQUEST_METHOD'] ?? '') !== 'POST') {
    reply(405, ['ok' => false, 'error' => 'method_not_allowed']);
}
// The secret the Grindwatch operator gave you: from the environment (SetEnv in the vhost) or a
// file outside the web root, never from the code repository.
$secret = (string) getenv('GRINDWATCH_FEED_SECRET');
if (strlen($secret) < 32) {
    reply(503, ['ok' => false, 'error' => 'ingest_not_configured']);
}
$body = file_get_contents('php://input', false, null, 0, MAX_BODY + 1);
if ($body === false || strlen($body) > MAX_BODY) {
    reply(413, ['ok' => false, 'error' => 'too_large']);
}
$ts  = (string) ($_SERVER['HTTP_X_GRINDWATCH_TIMESTAMP'] ?? '');
$sig = (string) ($_SERVER['HTTP_X_GRINDWATCH_SIGNATURE'] ?? '');
if (!ctype_digit($ts) || abs(time() - (int) $ts) > MAX_SKEW) {
    reply(401, ['ok' => false, 'error' => 'stale_or_missing_timestamp']);
}
if (!hash_equals('sha256=' . hash_hmac('sha256', $ts . '.' . $body, $secret), $sig)) {
    reply(401, ['ok' => false, 'error' => 'bad_signature']);
}
$batch = json_decode($body, true, 64);
if (!is_array($batch) || ($batch['schema'] ?? null) !== 1 || !is_array($batch['offers'] ?? null) || !is_array($batch['removed'] ?? null)) {
    reply(400, ['ok' => false, 'error' => 'unsupported_schema']);
}

try {
    $pdo = new PDO((string) getenv('MARKET_DSN'), (string) getenv('MARKET_USER'), (string) getenv('MARKET_PASS'), [
        PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
    ]);
    $cols = ['id', 'seq', 'item', 'base_item', 'item_id', 'refine', 'kind', 'price', 'amount', 'merchant', 'shop',
             'map', 'map_code', 'x', 'y', 'server', 'source', 'seen_at', 'offer_json', 'received_at'];
    $set = implode(', ', array_map(fn ($c) => "$c = :$c", array_slice($cols, 1)));
    // Only a newer state replaces the one kept: a batch that comes twice or late changes nothing.
    $update = $pdo->prepare("UPDATE gw_offers SET $set WHERE id = :id AND seq < :newer");
    $insert = $pdo->prepare('INSERT IGNORE INTO gw_offers (' . implode(', ', $cols) . ') VALUES (:' . implode(', :', $cols) . ')');
    $delete = $pdo->prepare('DELETE FROM gw_offers WHERE id = :id AND seq < :seq');

    $pdo->beginTransaction();
    foreach ($batch['offers'] as $o) {
        $row = [
            'id' => (int) $o['id'], 'seq' => (int) $o['seq'],
            'item' => (string) $o['item'], 'base_item' => (string) $o['base_item'],
            'item_id' => isset($o['item_id']) ? (int) $o['item_id'] : null, 'refine' => (int) $o['refine'],
            'kind' => $o['kind'] === 'buying' ? 'buying' : 'vending',
            'price' => (int) $o['price'], 'amount' => isset($o['amount']) ? (int) $o['amount'] : null,
            'merchant' => $o['merchant'] ?? null, 'shop' => $o['shop'] ?? null,
            'map' => $o['map'] ?? null, 'map_code' => $o['map_code'] ?? null,
            'x' => isset($o['x']) ? (int) $o['x'] : null, 'y' => isset($o['y']) ? (int) $o['y'] : null,
            'server' => (string) $o['server'], 'source' => (string) $o['source'], 'seen_at' => (int) $o['seen_at'],
            'offer_json' => json_encode($o, JSON_UNESCAPED_UNICODE), 'received_at' => time(),
        ];
        $update->execute($row + ['newer' => $row['seq']]);
        if ($update->rowCount() === 0) {
            $insert->execute($row);   // new offer; a row with this or a higher seq stays as it is
        }
    }
    foreach ($batch['removed'] as $r) {
        $delete->execute(['id' => (int) $r['id'], 'seq' => (int) $r['seq']]);
    }
    $pdo->commit();
} catch (Throwable $e) {
    if (isset($pdo) && $pdo->inTransaction()) {
        $pdo->rollBack();
    }
    error_log('grindwatch feed: ' . $e->getMessage());
    reply(500, ['ok' => false, 'error' => 'storage_failed']);   // the server sends the batch again
}
reply(200, ['ok' => true, 'stored' => count($batch['offers']), 'removed' => count($batch['removed'])]);
```

Values are bound as parameters, never put into SQL text: item names, merchant names and shop titles are free text read from the game ("★Silk", "Hödr", `'`).

## Testing your endpoint

A correctly signed, empty batch, from any shell with `openssl` and `curl`:

```bash
secret='<the 64 hex digits>'
ts=$(date +%s)
body='{"schema":1,"source":"grindwatch","client":"test","delivery":"0-0","sent_at":'"$ts"',"offers":[],"removed":[],"more":false}'
sig=$(printf '%s.%s' "$ts" "$body" | openssl dgst -sha256 -hmac "$secret" | sed 's/^.* //')
curl -sS https://einh-guild.de/market-api/ingest.php -H 'Content-Type: application/json' -H "X-Grindwatch-Timestamp: $ts" -H "X-Grindwatch-Signature: sha256=$sig" --data-binary "$body"
```

Expected answer: `{"ok":true,"stored":0,"removed":0}`. With a wrong secret it must be 401.
