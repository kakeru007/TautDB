'use strict';

/* =====================================================================
   TautDB — English User Guide HTML (#help-body)
   Mirrors all 16 help sections in index.html for instant ID/EN switching.
   ===================================================================== */
window.HELP_EN_HTML = `
<section data-help="mulai">
<h2>1. Quick Start</h2>
<p><b>Layout.</b> The top bar holds Home, Connections, Designer, SQL Query, <b>Migration ▾</b>, <b>Tools ▾</b>, Settings, and Guide. The <b>Migration</b> menu groups upgrade and transfer workflows: Upgrade Audit, Clone Database, Merge Databases, Custom Transfer, Saved Mappings, Batch Pipeline, Export / Import, and Reports. On narrower screens, topbar items collapse to icons (hover to preview tooltips).</p>
<p>The left sidebar is the live <b>Database Explorer</b> (available across views). Use <b>↻</b> next to the connection dropdown to refresh databases &amp; tables from the server (e.g. after running migrations), or toggle the panel with <kbd>⌘B</kbd>.</p>
<ol class="steps-list">
  <li><b>Add connections</b> in <a data-view-link="conn">Connections</a>: organize servers into groups, set environment indicators, marker colors, custom tags, optional <b>Read-Only mode</b>, or <b>SSH Tunnel</b>. Click <b>Test Connection</b>, then <b>Save</b>.</li>
  <li><b>Audit</b> legacy servers in <b>Migration</b> → <a data-view-link="audit">Upgrade Audit</a> to spot compatibility issues before migrating.</li>
  <li><b>Clone or Merge</b> databases safely via <a data-view-link="clone">Clone Database</a> or <a data-view-link="merge">Merge Databases</a>, or inspect/modify schemas in <a data-view-link="designer">DB Designer</a>.</li>
  <li><b>Custom Transfer</b> (<a data-view-link="transfer">Custom Transfer</a>) lets you remap columns, join lookup tables, apply expressions &amp; transforms, and validate every row in strict mode.</li>
  <li><b>Run SQL</b> in <a data-view-link="query">SQL Query</a> — safely defaulting to <b>Read-only</b> mode, with <kbd>⇧⌘F</kbd> formatting and inline grid editing.</li>
  <li><b>Review Reports</b> in <b>Migration</b> → <a data-view-link="reports">Reports</a>. Every migration, audit, clone, merge, and dump is logged with CRC32 checksums.</li>
</ol>
<div class="callout">💡 Core principle: <b>no data is changed without your preview and explicit confirmation</b>. Strict mode and transactional rollbacks guard every write step.</div>
<h3>Side-by-Side LTS Upgrade Workflow</h3>
<p>TautDB never overwrites a live production engine in place. Instead, provision a modern LTS target alongside your legacy server, verify every table checksum, test your application, and switch over cleanly.</p>
<ol class="steps-list">
  <li><b>Inspect lifecycle status</b> via <a data-view-link="conn">Connections</a> → Test Connection / ℹ Server Details. <span class="badge err">CRITICAL</span> means EOL with no security updates.</li>
  <li><b>Take a full backup</b> of your legacy server before touching anything.</li>
  <li><b>Provision an LTS target</b> (e.g. MariaDB 11.4, MySQL 8.4, PostgreSQL 17) — use <b>🚀 Provision LTS Target…</b> to generate Compose/CLI snippets or spin up a local Docker staging container.</li>
  <li><b>Run Audit &amp; Clone</b> (enable MyISAM → InnoDB, Zero Dates → NULL, copy views/routines/triggers/events), verify every table shows <span class="badge ok">Verified identical</span>.</li>
  <li><b>Recreate users &amp; GRANTs</b> manually, test your application, perform a final cutover sync, and keep the legacy server untouched as your instant rollback path.</li>
</ol>
</section>

<section data-help="koneksi">
<h2>2. Connections, Groups, Read-Only &amp; SSH Tunnel</h2>
<p>TautDB supports <b>MariaDB</b>, <b>MySQL</b>, <b>PostgreSQL</b>, and <b>SQLite</b> (local files). Explorer, Data Preview, <b>SQL Query</b> (with inline grid edit &amp; Value/JSON Inspector), <b>CSV/Excel Export &amp; Import</b>, and cross-engine <b>Custom Transfer</b> work across all four engines. <b>PostgreSQL</b> additionally has the Visual Designer, Global Find, Server Monitor, Upgrade Audit, Clone Database (PostgreSQL → PostgreSQL), and Schema Sync (PostgreSQL → PostgreSQL; every change runs in <b>one transaction</b>, so a failure changes nothing). PostgreSQL Schema Sync compares tables, columns, btree indexes and foreign keys; new tables are created in foreign-key order, <i>serial</i> columns become <i>identity</i>, and partitioned tables are skipped. Special indexes (GIN, partial, expression) and <code>CHECK</code> constraints are only reported when they differ (not synced automatically), except on new tables, which are copied completely. SQL Export / Import is also available for PostgreSQL (per schema, atomic single-transaction import, plain <code>pg_dump</code> files). The <b>view / function / procedure editor</b> also works on PostgreSQL: functions and procedures are listed with their argument list (e.g. <code>calc(p_id integer)</code>) because names can be overloaded; saving runs in <b>one transaction</b> (when view columns or a function's return type change, the object is recreated with its comment, privileges and owner kept; renaming or changing arguments drops the old version; a definition that fails, would overwrite another object, or lands in another schema is rolled back entirely), and <b>Read-only</b> runs use <code>BEGIN READ ONLY</code> followed by ROLLBACK. Merge Databases also works on PostgreSQL (several schemas → one schema). SQLite has none of these tools.</p>
<table class="doc">
<tr><th>Field</th><th>Details</th></tr>
<tr><td>Group / Folder</td><td>Organize connections into collapsible folders (e.g. Production, Client A, Local). You can also drag connections onto group headers or right-click / click <code>⋯</code> in the list.</td></tr>
<tr><td>Label / Tag &amp; Marker Color</td><td>Assign custom tags (<code>CRITICAL</code>, <code>PRIMARY</code>, <code>REPORTING</code>) and color strips. Connections marked Production or Red show clear danger highlights and target warnings.</td></tr>
<tr><td>Read-Only Mode</td><td>Enforced in the Rust backend: blocks all <code>INSERT</code>, <code>UPDATE</code>, <code>DELETE</code>, DDL, imports, schema syncs, transfers, and <code>KILL</code> commands targeting that connection.</td></tr>
<tr><td>SSH Tunnel (Bastion)</td><td>Uses macOS OpenSSH (<code>/usr/bin/ssh</code>) for transparent local port forwarding with Private Key, SSH Password (stored safely in macOS Keychain via <code>SSH_ASKPASS</code>), or SSH Agent / <code>~/.ssh/config</code>.</td></tr>
<tr><td>Encryption (TLS/SSL)</td><td><b>Full verify</b> verifies certificate chain + hostname; <b>Verify CA</b> checks private/self-signed CA without hostname check; <b>Off</b> leaves traffic unencrypted.</td></tr>
</table>
<div class="callout warn">⚠ <b>macOS "Local Network" Permission</b>. If connecting to a LAN server fails with <code>No route to host (os error 65)</code>, open <i>System Settings → Privacy &amp; Security → Local Network</i>, enable <b>TautDB</b>, and restart the app.</div>
</section>

<section data-help="designer">
<h2>3. DB Designer</h2>
<p>Browse databases/schemas, tables, views, functions, and procedures in the left Explorer sidebar (<kbd>⌘B</kbd> to toggle, <kbd>⌘⇧D</kbd> to switch database). Clicking any table opens Columns, Indexes, Foreign Keys, Options, DDL, and the live Data browser.</p>
<ul>
  <li><b>Columns &amp; Keys</b>: edit names, types, lengths, Unsigned, Nullable, Defaults, Auto-Increment, Primary Keys, Indexes (<code>PRIMARY</code>, <code>UNIQUE</code>, <code>INDEX</code>, <code>FULLTEXT</code>, <code>SPATIAL</code>), and Foreign Keys with searchable dropdowns. For PostgreSQL an index also has a <i>Method</i> (btree, hash, GIN, GiST, SP-GiST, BRIN), keys that are expressions (<code>lower(name)</code>) or use an opclass/<code>DESC</code> (type it in the box, press Enter), <i>INCLUDE</i>, <i>WHERE</i> (partial), <i>WITH</i> (e.g. <code>fillfactor=70</code>), and an optional <b>Non-blocking (CONCURRENTLY)</b> toggle on existing tables to run <code>CREATE/DROP INDEX CONCURRENTLY</code> outside a transaction. EXCLUDE constraints and <code>NULLS NOT DISTINCT</code> indexes are not shown or touched. In <b>▶ Run</b> for functions/procedures, PostgreSQL <code>RAISE NOTICE</code> messages are displayed alongside results.</li>
  <li><b>Laravel helpers</b>: quick buttons <b>+ timestamps</b> and <b>+ soft delete</b> add standard columns in one click.</li>
  <li><b>SQL Preview (<kbd>⌘S</kbd>)</b>: every schema edit previews exact <code>ALTER</code>/<code>CREATE</code> statements before applying in strict mode, rejecting stale schemas if modified concurrently.</li>
  <li><b>Data tab</b>: sort, filter across columns, copy/export CSV &amp; Excel, or click any cell to open the <b>Value / JSON Inspector</b> drawer.</li>
  <li><b>Editing in the Data tab</b>: tables with a <code>PRIMARY KEY</code> / <code>UNIQUE NOT NULL</code> on a non-Read-Only connection show <b>✎ Edit rows</b>; <b>Save changes</b> runs one transaction keyed on the primary key + old values. Generated, binary, and text values over 20,000 characters are locked 🔒.</li>
  <li><b>🔒 Start Transaction</b> holds every Data-tab change until you press <b>Commit</b> or <b>Rollback</b> in the yellow banner. While it is open the table stays locked for other sessions, so saving the table structure or dropping the table/database first asks you to finish the transaction. Not available on non-transactional engines (MyISAM/Aria).</li>
</ul>
</section>

<section data-help="query">
<h2>4. SQL Query &amp; Grid Editing</h2>
<ol>
  <li>Select a connection and database, write SQL, and press <kbd>⌘↵</kbd> (runs selection or statement at cursor; <kbd>⇧⌘↵</kbd> runs all). Multi-statement scripts and <code>DELIMITER</code> blocks are supported.</li>
  <li>Press <b>✨ Format (<kbd>⇧⌘F</kbd>)</b> to format selected SQL or the full tab (supports <kbd>⌘Z</kbd> Undo and preserves strings, comments, and PostgreSQL <code>$$</code> dollar-quotes).</li>
  <li>Press <kbd>⌃Space</kbd> or <kbd>⌥Esc</kbd> for schema-aware autocomplete (tables, columns via alias, keywords, functions).</li>
</ol>
<table class="doc">
<tr><th>Execution Mode</th><th>Behavior</th></tr>
<tr><td>🔒 Read-only (default)</td><td>Only read queries (<code>SELECT</code>, <code>SHOW</code>, <code>DESCRIBE</code>, <code>EXPLAIN</code>, <code>WITH</code>, <code>USE</code>), executed inside a <code>READ ONLY</code> snapshot and rolled back.</td></tr>
<tr><td>↩ Transaction</td><td>Holds writes uncommitted until you click <b>Commit</b> or <b>Rollback</b>. Each tab keeps its own independent session.</td></tr>
<tr><td>⚡ Auto-commit</td><td>Commits each statement immediately; destructive commands prompt for confirmation.</td></tr>
</table>
<h3>Inline Grid Editing &amp; Value/JSON Inspector</h3>
<ul>
  <li>Single-table queries with a <code>PRIMARY KEY</code> / <code>UNIQUE NOT NULL</code> show <b>✎ Edit data</b>. Double-click cells (or press <kbd>Enter</kbd>) to edit, add rows with <b>+ Row</b>, or mark rows for deletion. Changes apply inside one atomic transaction with optimistic concurrency checks.</li>
  <li><b>JOIN results</b>: pick one table under <b>Edit table</b>; only that table's columns open up. Its key columns must be selected, otherwise the table shows 🔒 with the reason. If the same table row appears several times, every occurrence changes and is saved as one UPDATE. Unmatched LEFT JOIN rows are locked, and rows cannot be added or deleted.</li>
  <li><b>Self-joins</b> are editable per alias on MariaDB/MySQL. On PostgreSQL and SQLite, a table used more than once in FROM is read-only.</li>
  <li>Results are read-only for views (on PostgreSQL, other tables in the same JOIN stay editable), GROUP BY/DISTINCT/UNION/aggregates, tables without a key, or when the key column is not selected. The <b>source</b> column counts, not its alias: <code>parent_id AS id</code> is not treated as column <code>id</code>.</li>
  <li>Click any cell in read-only results (or <code>Alt+Click</code> / double-click locked cells in edit mode) to open the <b>Value / JSON Inspector</b> side drawer with automatic JSON pretty-print, validation, Minify, Wrap toggle, and direct cell updates.</li>
  <li>In <b>↩ Transaction</b> mode with an open transaction, <b>Apply to Transaction</b> runs grid edits inside that same transaction (SAVEPOINT): they become permanent on <b>Commit</b> and are all undone by <b>Rollback</b>.</li>
</ul>
<p>Connections marked <b>Read-Only</b> always run like <b>🔒 Read-only</b> mode at the database level, whatever mode is selected, so <code>WITH … DELETE</code>, <code>EXPLAIN ANALYZE UPDATE</code>, or functions that write data are still rejected by the server.</p>
</section>

<section data-help="kunci">
<h2>5. App Lock (Touch ID &amp; Password)</h2>
<ul>
  <li>Enable startup &amp; idle locking in <a data-view-link="settings">Settings</a> or press <kbd>⌃⌘L</kbd> to lock immediately. Unlock with <b>Touch ID</b> or your macOS login password, plus an optional PBKDF2-hashed App Password stored in macOS Keychain.</li>
  <li>While locked, the backend rejects all database commands at the dispatch layer.</li>
</ul>
</section>

<section data-help="audit">
<h2>6. Upgrade Readiness Audit</h2>
<p>Open <b>Migration</b> → <a data-view-link="audit">Upgrade Audit</a> (<kbd>⌘5</kbd>) to scan a source server (read-only) and optionally compare against a target server version. Checks engine types (MyISAM/Aria), <code>0000-00-00</code> dates, missing Primary Keys, newly reserved keywords, orphaned <code>DEFINER</code> accounts, charset/row format, and routine/trigger/event counts.</p>
<h3>Audit for PostgreSQL</h3>
<p>For a PostgreSQL source the audit checks (a PostgreSQL target is optional but needed for some checks): <b>version</b> (older target = error); <b>extensions</b> missing on the target (error; available ones must be created with <code>CREATE EXTENSION</code>, Clone does not); <b>encoding / collation</b> differences (text ordering changes; indexes and UNIQUE on text may behave differently, <code>REINDEX</code> if needed); <b>removed types / WITH OIDS</b> for sources older than 12 (error); tables without a <b>primary key</b>; <b>inheritance</b>, <b>UNLOGGED</b> and <code>GENERATED ALWAYS</code> identity; <b>large objects</b> and owners/GRANTs (copied when enabled); and base types with C-language I/O functions (copied, but require their shared library on target). Functions, triggers, aggregates (including ordered-set/hypothetical), enum/domain/composite/range types, standalone sequences, and partitioned tables (with comments) are copied by Clone.</p>
</section>

<section data-help="clone">
<h2>7. Clone Database</h2>
<p>Open <b>Migration</b> → <a data-view-link="clone">Clone Database</a> (<kbd>⌘6</kbd>) to copy full databases safely:</p>
<ol>
  <li>Rewrites DDL as requested (MyISAM → InnoDB, <code>0000-00-00</code> → NULL, <code>ROW_FORMAT=DYNAMIC</code>, <code>utf8mb4</code>) while deferring Foreign Keys until all rows are loaded.</li>
  <li>Transfers data per table in a single transaction sized to target <code>max_allowed_packet</code>, followed by per-column &amp; per-row CRC32 checksum verification.</li>
  <li>Creates views (in dependency order), routines, triggers, and disabled events last so triggers never mutate migrated data.</li>
</ol>
<div class="callout">💡 <b>Source and target cannot be the same database.</b> The app checks the actual server, not just the connection profile: two profiles for the same server (e.g. <code>localhost</code> and <code>127.0.0.1</code>) with the same database name are rejected before anything is written. This also applies to PostgreSQL schemas and Merge Databases.</div>
<h3>PostgreSQL → PostgreSQL</h3>
<p>When both sides are PostgreSQL (e.g. 13 → 17), Clone copies one <b>schema</b>: tables (columns, identity, defaults, comments, primary key), data with checksum verification, then unique/check/exclusion constraints and secondary indexes exactly as on the source (GIN, partial and expression indexes included). <b>Foreign keys</b> are added after all data is loaded (<code>DEFERRABLE</code> preserved), so table order does not matter. <i>serial</i> columns become <i>identity</i>, <code>GENERATED ALWAYS</code> identity becomes <code>BY DEFAULT</code> so rows can be copied (noted in the report), and sequences are advanced to <code>max(column)+1</code>. <b>Copy views</b> creates views &amp; materialized views in dependency order.</p>
<div class="callout warn">⚠ <b>PostgreSQL Clone notes</b>: Object comments (views, view columns, partition tables &amp; columns, sequences, indexes, types, functions/procedures/aggregates, triggers, constraints and the schema) are copied. Aggregates (including moving-aggregate, ordered-set &amp; hypothetical <code>WITHIN GROUP</code>) and custom base types are copied; base types with C-language I/O functions are created but need that library installed on the target (reported as warnings). Composite/range types, standalone sequences, partitioned tables (with sub-partitions, indexes and identity position) and privileges <i>are</i> copied; the <i>Move object owners</i> option sets owners to the source roles and <i>Copy large objects</i> copies every large object of the database with the same OID (md5-verified; an existing OID with different content is never overwritten and is reported as failed); GRANTs are applied only for roles that exist on the target server (others are listed as skipped — create the role and re-run). Enum/domain types, functions/procedures and triggers are also copied (types and functions before the tables, triggers last so they do not fire while data is copied). Cross-engine Clone is not available — use Transfer.</div>
</section>

<section data-help="merge">
<h2>8. Merge Databases</h2>
<p><b>PostgreSQL</b>: merges <b>schemas</b> into one schema (e.g. <code>public</code>, <code>hr</code>, <code>sales</code> → <code>app</code> with <code>hr_employees</code>, <code>sales_orders</code>). The preview checks collisions for tables, views, types, functions/procedures (by signature), indexes/sequences/partitions and names over 63 bytes. Each source schema is cloned with the PostgreSQL Clone flow (checksum-verified data, exact constraints/indexes, types, functions, views, triggers, comments, privileges) into a temporary schema in the target database — using the source name itself when it is free or empty there, so foreign keys and views between merged schemas stay correct — and then, in <b>one transaction</b>, every object is prefixed and moved into the target schema; foreign keys, views, defaults and triggers follow automatically because PostgreSQL tracks them by OID. On failure everything rolls back and the temporary schemas are removed. Function bodies are not rewritten (functions still naming old tables or the source schema are reported as warnings); within the same database, schemas that reference each other cannot be merged together.</p>
<p>Open <b>Migration</b> → <a data-view-link="merge">Merge Databases</a> to consolidate multiple databases (e.g. <code>app</code>, <code>app_hr</code>, <code>app_sales</code>) into one schema with configurable prefixes, upfront collision checks, cross-database Foreign Key re-linking, and checksum verification.</p>
</section>

<section data-help="transfer">
<h2>9. Custom Transfer (Schema Mapping)</h2>
<p>Open <b>Migration</b> → <a data-view-link="transfer">Custom Transfer</a> (<kbd>⌘7</kbd>) for cross-schema or cross-engine table migrations (MariaDB ↔ MySQL ↔ PostgreSQL ↔ SQLite):</p>
<ul>
  <li><b>Mapping modes</b>: 1:1 column copy, multi-column join, fixed value, <code>NULL</code>, custom SQL expression, chained <b>Lookup</b> (legacy code → new parent ID), manual <b>Value Map</b>, <b>First Filled Column</b> priority merge, and skip.</li>
  <li><b>Full Validation (<kbd>⌘↵</kbd>)</b>: scans source rows up front to catch NULL-in-NOT-NULL, length overflows, invalid dates, non-numeric strings, and missing lookups — with direct <b>Fix ▾</b> quick actions and CSV export of skipped rows.</li>
  <li><b>Source ≠ target</b>: the target table cannot be the source table or a joined table, even through another connection profile that points to the same database.</li>
  <li><b>Atomic &amp; Checksummed</b>: writes in strict mode with total rollback on error and CRC32 verification afterward.</li>
</ul>
</section>

<section data-help="multi">
<h2>10. Data Transfer (many tables)</h2>
<p>Open <b>Migration</b> → <a data-view-link="multi">Data Transfer</a> to move the data of many tables at once into tables that <b>already exist</b>, on the same or a different engine (MariaDB, MySQL, PostgreSQL, SQLite).</p>
<ol>
  <li>Select the <b>source</b> and <b>target</b> connection &amp; database (or schema). Tables and columns with the same name are matched automatically; letter case is ignored when there is no exact match.</li>
  <li>Tick the tables to move. The target table can be changed, and the <b>✎</b> button opens its column pairs.</li>
  <li>Choose an <b>Action</b> per table: <i>Add data</i> (fails on duplicate keys), <i>Add, skip duplicates</i>, <i>Add / update</i>, or <i>Empty, then fill</i> (needs confirmation).</li>
  <li>Click <b>Validate All Tables</b>. All data is checked without writing anything. <b>Start Transfer</b> unlocks when there are no errors.</li>
</ol>
<ul>
  <li><b>Order</b> follows the foreign keys on the target: parent tables are filled before child tables.</li>
  <li><b>One transaction per table</b>, checksum-verified. If a table fails, only that table is rolled back; finished tables stay saved.</li>
  <li><b>Empty, then fill is rejected</b> when another table with data references the table through a foreign key, because <code>ON DELETE CASCADE</code> could delete its rows too. Empty the child table first, or use <i>Add / update</i>.</li>
</ul>
<div class="callout">💡 Target tables do not exist yet? Use <a data-view-link="clone">Clone Database</a> for the same engine family; for a different engine create them first in <a data-view-link="designer">DB Designer</a>. Need joined columns, lookups, or transforms? Use <a data-view-link="transfer">Custom Transfer</a>.</div>
</section>

<section data-help="pemetaan">
<h2>11. Saved Mappings &amp; Batch Pipeline</h2>
<p>Save Custom Transfer configurations with <kbd>⌘S</kbd> into <code>mappings.json</code>, inspect or rename them in <a data-view-link="maps">Saved Mappings</a>, share via <code>.json</code> Export/Import, and chain multiple mappings sequentially in <a data-view-link="pipeline">Batch Pipeline</a> with mass preflight validation.</p>
</section>

<section data-help="dump">
<h2>12. Export / Import Database (.sql / .sql.gz)</h2>
<p>Open <b>Migration</b> → <a data-view-link="dump">Export / Import</a> to stream consistent read-only SQL dumps (plain or gzipped) with embedded TautDB table checksum headers, preview external dumps before running, flag risky statements (<code>DROP</code>/<code>TRUNCATE</code>), and verify restored tables on import.</p>
<h3>PostgreSQL</h3>
<p>Also works for PostgreSQL connections; &ldquo;database&rdquo; means <b>schema</b>. Differences:</p>
<ul>
  <li><b>No schema names in the file</b>: it runs with <code>search_path</code> set to the target schema you pick, so it can be loaded into a schema with a different name. Order: enum/domain types → functions → tables + data (+ constraints, indexes, sequence positions) → foreign keys → views &amp; materialized views → triggers (they do not fire while data loads).</li>
  <li>Data is written as <code>INSERT</code>; per-column/row checksums are recorded and <b>verified on import</b>, as for MariaDB/MySQL.</li>
  <li><b>Atomic import</b> (default, &ldquo;Stop at first error&rdquo;): the whole import runs in <b>one transaction</b>; on any failure everything is rolled back and the target schema is unchanged. Turn the option off to continue after errors (each statement stands alone, not atomic).</li>
  <li>Plain-text <code>pg_dump</code> files can be imported, including <code>COPY … FROM stdin</code> blocks. Owners, <code>GRANT</code>/<code>REVOKE</code>, <code>CREATE/DROP DATABASE</code>, transaction commands and <code>psql</code> meta-commands (<code>&#92;connect</code>, <code>&#92;restrict</code>) are skipped. Schema names written in the file (e.g. <code>public.table</code>) are used as-is.</li>
  <li>Functions whose body mentions the source schema name are written as-is with a warning. Aggregates (including ordered-set &amp; hypothetical), base types, composite/range types, standalone sequences, partitioned tables (including partition comments) and (optionally) owners, privileges and large objects are included.</li>
</ul>
</section>

<section data-help="erd">
<h2>13. ERD Diagram</h2>
<p>Open <b>Tools</b> → <a data-view-link="erd">ERD Diagram</a>, or right-click a database in the explorer → <b>View ERD Diagram</b> (right-click a table → <b>Show in ERD Diagram</b> highlights that table). Works with MariaDB, MySQL, PostgreSQL (per schema), and SQLite. It reads structure only; table data is never read or changed.</p>
<ol>
  <li>Pick a connection &amp; database. All tables, columns, primary keys, and foreign keys are read at once and laid out automatically: parent tables on the left, child tables on the right, unrelated tables below.</li>
  <li>Line notation: two bars at the parent end (<i>exactly one</i>), a crow's foot at the child end (<i>many</i>). A dashed line with a circle means the FK column is nullable (optional relation). <b>PK</b> and <b>FK</b> badges precede column names; hover a column or line for details (FK target, <code>ON DELETE</code>/<code>ON UPDATE</code>).</li>
  <li><b>Click</b> a table to highlight its relations (other tables are dimmed); click the background to clear. <b>Double-click</b> opens its structure in the Designer; right-click for more (focus, view data, open in SQL Query).</li>
  <li>Drag the background or scroll to pan; <kbd>⌘</kbd>/<kbd>Ctrl</kbd> + scroll (or trackpad pinch) to zoom. With the diagram focused: <kbd>+</kbd>/<kbd>−</kbd> zoom, <kbd>0</kbd> fit all, arrow keys pan, <kbd>Esc</kbd> clears the highlight.</li>
  <li>Drag tables to arrange them; positions are saved per connection &amp; database. <b>Re-arrange</b> returns to the automatic layout.</li>
  <li><b>Find table</b> marks matching tables; <kbd>Enter</kbd> focuses the first match and its relations. <b>Key columns only</b> hides non-PK/FK columns; <b>Show views</b> includes views (dashed border, no relations).</li>
  <li><b>Export SVG…</b> saves the diagram (current positions, active theme colors) as an <code>.svg</code> file you can open in a browser or insert into documents. Existing files are only replaced after confirmation.</li>
</ol>
<div class="callout">💡 Relations to tables in another database (MariaDB/MySQL) are not drawn as lines; their count appears in the bottom status, and the FK column keeps its <b>FK</b> badge with the target in the tooltip. Tables with more than 30 columns are condensed (key columns are always shown).</div>
</section>

<section data-help="verifikasi">
<h2>14. Checksum Verification Badges</h2>
<table class="doc">
<tr><th>Badge</th><th>Meaning</th></tr>
<tr><td><span class="badge ok">Verified identical</span></td><td>Row count plus every per-column and per-row CRC32 checksum matched 100%.</td></tr>
<tr><td><span class="badge warn">Matched (type conversion)</span></td><td>Row count matched; checksum differed only on type-converted columns (e.g. text → DECIMAL).</td></tr>
<tr><td><span class="badge err">MISMATCH</span></td><td>Data differed (often caused by target triggers). Inspection details highlight exact mismatched columns.</td></tr>
</table>
</section>

<section data-help="keamanan">
<h2>15. Data Safety Guarantees</h2>
<ul>
  <li>Source snapshots run in <code>READ ONLY</code> transactions with UTC session timezone.</li>
  <li>Strict SQL mode rejects silent truncation; atomic mode rolls back entire batches on any error.</li>
  <li>Backend Read-Only connection locks block writes across Query, Transfer, Clone, Merge, Import, Diff, Designer, and Monitor.</li>
  <li>Database &amp; SSH passwords live exclusively in macOS Keychain — never written to JSON files.</li>
</ul>
</section>

<section data-help="laporan">
<h2>16. Audit Reports</h2>
<p>Every Audit, Clone, Merge, Transfer, Pipeline, Export, and Import saves a detailed JSON report in <code>~/Library/Application Support/TautDB/reports/</code> (viewable anytime via <kbd>⌘8</kbd>).</p>
</section>

<section data-help="masalah">
<h2>17. Troubleshooting</h2>
<table class="doc">
<tr><th>Message / Symptom</th><th>Cause &amp; Fix</th></tr>
<tr><td><code>No route to host (os error 65)</code></td><td>Enable <b>TautDB</b> under macOS <i>System Settings → Privacy &amp; Security → Local Network</i>.</td></tr>
<tr><td><code>Connection refused (os error 61)</code></td><td>Server port is closed, DB service stopped, or bound only to <code>127.0.0.1</code> (use SSH Tunnel for remote hosts).</td></tr>
<tr><td><code>SSH Tunnel failed</code></td><td>Check SSH host/user/port, Private Key permissions (<code>chmod 600</code>), or verify host key in <code>~/.ssh/known_hosts</code>.</td></tr>
<tr><td><code>Read-Only mode blocked</code></td><td>Disable Read-Only Mode in Connections only if writes are genuinely intended on that server.</td></tr>
</table>
</section>

<section data-help="pintasan">
<h2>18. Keyboard Shortcuts</h2>
<table class="doc">
<tr><td><kbd>⌘B</kbd></td><td>Toggle Database Explorer sidebar</td></tr>
<tr><td><kbd>⌘K</kbd></td><td>Open Command Palette (jump to views, tables, connections, saved mappings)</td></tr>
<tr><td><kbd>⌘⇧D</kbd></td><td>Quick-switch database in Explorer</td></tr>
<tr><td><kbd>⌘1</kbd> … <kbd>⌘9</kbd>, <kbd>⌘,</kbd></td><td>Switch views · Settings</td></tr>
<tr><td><kbd>⌃⌘L</kbd></td><td>Lock application</td></tr>
<tr><td><kbd>⇧⌘T</kbd></td><td>Cycle theme (Light → Dark → System)</td></tr>
<tr><td><kbd>⌘S</kbd></td><td>Save table/object design, SQL query, or Custom Transfer mapping</td></tr>
<tr><td><kbd>⌘↵</kbd> / <kbd>⇧⌘↵</kbd></td><td>Run query selection / run all statements</td></tr>
<tr><td><kbd>⇧⌘F</kbd></td><td>Format SQL (selection or active tab)</td></tr>
<tr><td><kbd>⌘/</kbd></td><td>Toggle SQL line comments</td></tr>
<tr><td><kbd>⌘T</kbd> / <kbd>⇧⌘[</kbd> / <kbd>⇧⌘]</kbd></td><td>New query tab / previous / next tab</td></tr>
<tr><td><kbd>⌃Space</kbd> / <kbd>⌥Esc</kbd></td><td>Trigger SQL autocomplete manually</td></tr>
<tr><td><kbd>Esc</kbd></td><td>Close drawer, dialog, or dropdown</td></tr>
</table>
</section>
`;
