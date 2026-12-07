'use strict';

/* =====================================================================
   TautDB — Lightweight Dialect-Aware SQL Formatter
   Supports MariaDB / MySQL / PostgreSQL (incl. $$ dollar quotes) / SQLite
   Zero dependencies; exposes window.formatSql and CommonJS module.exports.
   ===================================================================== */
(function (root) {
  const KEYWORDS = new Set([
    'SELECT', 'DISTINCT', 'ALL', 'FROM', 'WHERE', 'AND', 'OR', 'NOT', 'IN', 'IS', 'NULL',
    'TRUE', 'FALSE', 'AS', 'ON', 'USING', 'JOIN', 'INNER', 'LEFT', 'RIGHT', 'FULL', 'OUTER',
    'CROSS', 'NATURAL', 'STRAIGHT_JOIN', 'GROUP', 'BY', 'HAVING', 'ORDER', 'ASC', 'DESC',
    'LIMIT', 'OFFSET', 'FETCH', 'FIRST', 'NEXT', 'ROWS', 'ONLY', 'UNION', 'INTERSECT', 'EXCEPT',
    'INSERT', 'INTO', 'VALUES', 'VALUE', 'REPLACE', 'UPDATE', 'SET', 'DELETE', 'RETURNING',
    'DUPLICATE', 'KEY', 'CONFLICT', 'DO', 'NOTHING', 'CASE', 'WHEN', 'THEN', 'ELSE', 'END',
    'BETWEEN', 'LIKE', 'ILIKE', 'REGEXP', 'RLIKE', 'EXISTS', 'ANY', 'SOME', 'OVER', 'PARTITION',
    'WITH', 'RECURSIVE', 'CREATE', 'ALTER', 'DROP', 'TRUNCATE', 'TABLE', 'VIEW', 'INDEX',
    'DATABASE', 'SCHEMA', 'IF', 'PRIMARY', 'FOREIGN', 'REFERENCES', 'UNIQUE', 'CHECK', 'DEFAULT',
    'AUTO_INCREMENT', 'SERIAL', 'ENGINE', 'CHARSET', 'COLLATE', 'COMMENT', 'CASCADE', 'RESTRICT',
    'ADD', 'COLUMN', 'MODIFY', 'CHANGE', 'RENAME', 'TO', 'SHOW', 'EXPLAIN', 'ANALYZE', 'DESCRIBE',
    'USE', 'BEGIN', 'START', 'TRANSACTION', 'COMMIT', 'ROLLBACK', 'FOR', 'LOCK', 'CALL', 'CAST',
  ]);

  const MULTI_WORDS = [
    ['ON', 'DUPLICATE', 'KEY', 'UPDATE'],
    ['LEFT', 'OUTER', 'JOIN'],
    ['RIGHT', 'OUTER', 'JOIN'],
    ['FULL', 'OUTER', 'JOIN'],
    ['SELECT', 'DISTINCT'],
    ['INNER', 'JOIN'],
    ['LEFT', 'JOIN'],
    ['RIGHT', 'JOIN'],
    ['FULL', 'JOIN'],
    ['CROSS', 'JOIN'],
    ['NATURAL', 'JOIN'],
    ['GROUP', 'BY'],
    ['ORDER', 'BY'],
    ['UNION', 'ALL'],
    ['INSERT', 'INTO'],
    ['REPLACE', 'INTO'],
    ['DELETE', 'FROM'],
    ['CREATE', 'TABLE'],
    ['ALTER', 'TABLE'],
    ['DROP', 'TABLE'],
    ['IS', 'NOT', 'NULL'],
    ['IS', 'NULL'],
    ['NOT', 'NULL'],
    ['NOT', 'IN'],
    ['NOT', 'EXISTS'],
    ['PRIMARY', 'KEY'],
    ['FOREIGN', 'KEY'],
  ];

  const MAJOR_CLAUSES = new Set([
    'SELECT', 'SELECT DISTINCT', 'FROM', 'WHERE', 'GROUP BY', 'HAVING', 'ORDER BY',
    'LIMIT', 'OFFSET', 'UNION', 'UNION ALL', 'INTERSECT', 'EXCEPT', 'INSERT INTO',
    'REPLACE INTO', 'VALUES', 'UPDATE', 'SET', 'DELETE FROM', 'ON DUPLICATE KEY UPDATE',
    'RETURNING', 'WITH', 'CREATE TABLE', 'ALTER TABLE', 'DROP TABLE',
  ]);

  const JOIN_CLAUSES = new Set([
    'JOIN', 'INNER JOIN', 'LEFT JOIN', 'LEFT OUTER JOIN', 'RIGHT JOIN', 'RIGHT OUTER JOIN',
    'FULL JOIN', 'FULL OUTER JOIN', 'CROSS JOIN', 'NATURAL JOIN', 'STRAIGHT_JOIN',
  ]);

  const COMMA_CLAUSES = new Set(['SELECT', 'SELECT DISTINCT', 'SET', 'GROUP BY', 'ORDER BY']);
  const LOGICAL_CLAUSES = new Set([
    'WHERE', 'HAVING', 'JOIN', 'INNER JOIN', 'LEFT JOIN', 'LEFT OUTER JOIN',
    'RIGHT JOIN', 'RIGHT OUTER JOIN', 'FULL JOIN', 'FULL OUTER JOIN', 'CROSS JOIN',
    'NATURAL JOIN', 'STRAIGHT_JOIN',
  ]);

  function tokenize(sql) {
    const tokens = [];
    let i = 0;
    const len = sql.length;

    while (i < len) {
      const ch = sql[i];
      if (/\s/.test(ch)) {
        i++;
        continue;
      }

      // Line comment: -- or #
      if ((ch === '-' && sql[i + 1] === '-') || ch === '#') {
        const start = i;
        while (i < len && sql[i] !== '\n') i++;
        tokens.push({ type: 'comment', text: sql.slice(start, i) });
        continue;
      }

      // Block comment: /* ... */
      if (ch === '/' && sql[i + 1] === '*') {
        const start = i;
        i += 2;
        while (i < len && !(sql[i] === '*' && sql[i + 1] === '/')) i++;
        if (i < len) i += 2;
        tokens.push({ type: 'comment', text: sql.slice(start, i) });
        continue;
      }

      // Single-quoted string or double-quoted / backtick identifier
      if (ch === "'" || ch === '"' || ch === '`') {
        const quote = ch;
        const start = i++;
        while (i < len) {
          if (quote !== '`' && sql[i] === '\\') {
            i += 2;
            continue;
          }
          if (sql[i] === quote) {
            if (sql[i + 1] === quote) {
              i += 2;
              continue;
            }
            i++;
            break;
          }
          i++;
        }
        tokens.push({ type: quote === "'" ? 'string' : 'ident', text: sql.slice(start, i) });
        continue;
      }

      // PostgreSQL dollar-quoted literal: $tag$ ... $tag$
      if (ch === '$') {
        const m = sql.slice(i).match(/^\$([A-Za-z_][A-Za-z0-9_]*)?\$/);
        if (m) {
          const tag = m[0];
          const closeIdx = sql.indexOf(tag, i + tag.length);
          const end = closeIdx >= 0 ? closeIdx + tag.length : len;
          tokens.push({ type: 'string', text: sql.slice(i, end) });
          i = end;
          continue;
        }
      }

      // Number
      if (/[0-9]/.test(ch) || (ch === '.' && /[0-9]/.test(sql[i + 1] || ''))) {
        const start = i;
        const m = sql.slice(i).match(/^(?:0x[0-9A-Fa-f]+|\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|\.\d+(?:[eE][+-]?\d+)?)/);
        if (m) {
          i += m[0].length;
          tokens.push({ type: 'number', text: sql.slice(start, i) });
          continue;
        }
      }

      // Identifier or keyword
      if (/[A-Za-z_]/.test(ch)) {
        const start = i;
        while (i < len && /[A-Za-z0-9_$]/.test(sql[i])) i++;
        const raw = sql.slice(start, i);
        const up = raw.toUpperCase();
        tokens.push({ type: KEYWORDS.has(up) ? 'kw' : 'word', text: raw, upper: up });
        continue;
      }

      // Multi-char operators
      const two = sql.slice(i, i + 2);
      const three = sql.slice(i, i + 3);
      if (three === '->>') {
        tokens.push({ type: 'op', text: three, tight: true });
        i += 3;
        continue;
      }
      if (['<=', '>=', '<>', '!=', ':=', '||', '&&', '->', '::'].includes(two)) {
        tokens.push({ type: 'op', text: two, tight: two === '::' || two === '->' });
        i += 2;
        continue;
      }

      if (ch === '(' || ch === ')' || ch === ',' || ch === ';' || ch === '.') {
        tokens.push({ type: 'punct', text: ch });
        i++;
        continue;
      }

      tokens.push({ type: 'op', text: ch, tight: false });
      i++;
    }

    return tokens;
  }

  function collapseMultiWords(tokens) {
    const out = [];
    let i = 0;
    while (i < tokens.length) {
      let matched = false;
      if (tokens[i].type === 'kw') {
        for (const seq of MULTI_WORDS) {
          if (i + seq.length <= tokens.length) {
            let ok = true;
            for (let k = 0; k < seq.length; k++) {
              if (tokens[i + k].type !== 'kw' || tokens[i + k].upper !== seq[k]) {
                ok = false;
                break;
              }
            }
            if (ok) {
              const joined = seq.join(' ');
              out.push({ type: 'kw', text: joined, upper: joined });
              i += seq.length;
              matched = true;
              break;
            }
          }
        }
      }
      if (!matched) {
        out.push(tokens[i]);
        i++;
      }
    }
    return out;
  }

  function isUnarySign(prev) {
    if (!prev) return true;
    if (prev.type === 'punct' && (prev.text === '(' || prev.text === ',' || prev.text === ';')) return true;
    if (prev.type === 'op' && !prev.tight) return true;
    if (prev.type === 'kw' && prev.upper !== 'NULL' && prev.upper !== 'TRUE' && prev.upper !== 'FALSE' && prev.upper !== 'END') {
      return true;
    }
    return false;
  }

  function formatStatement(tokens, { indent, uppercase }) {
    if (!tokens.length) return '';

    // Handle leading DELIMITER directive cleanly if somehow attached
    const merged = collapseMultiWords(tokens);
    let out = '';
    let level = 0;
    let curLineLvl = 0;
    let atLineStart = true;
    let prev = null;
    const parenStack = []; // each entry: { isSubquery, baseLevel, prevClause }
    const caseStack = [];
    let clauseStack = [''];
    let betweenPending = false;
    let unaryPending = false;

    const pad = (lvl = level) => indent.repeat(Math.max(0, lvl));
    const newline = (lvl = level) => {
      out = out.replace(/[ \t]+$/, '');
      if (out.length) out += '\n';
      curLineLvl = Math.max(0, lvl);
      out += pad(curLineLvl);
      atLineStart = true;
    };
    const append = (str) => {
      if (atLineStart) {
        out += str;
        atLineStart = false;
      } else {
        out += str;
      }
    };
    const needSpaceBefore = (tok) => {
      if (atLineStart || !out.length) return false;
      if (unaryPending) return false;
      if (tok.type === 'punct' && (tok.text === ',' || tok.text === ')' || tok.text === '.' || tok.text === ';')) return false;
      if (tok.type === 'op' && tok.tight) return false;
      if (prev && prev.type === 'punct' && (prev.text === '(' || prev.text === '.')) return false;
      if (prev && prev.type === 'op' && prev.tight) return false;
      if (tok.type === 'punct' && tok.text === '(' && prev && prev.type === 'word') return false;
      return true;
    };

    for (let i = 0; i < merged.length; i++) {
      const tok = merged[i];
      const next = merged[i + 1] || null;
      const curClause = clauseStack[clauseStack.length - 1] || '';

      if (tok.type === 'comment') {
        if (tok.text.startsWith('/*')) {
          if (!atLineStart && prev && prev.type !== 'punct') append(' ');
          append(tok.text);
        } else {
          if (!atLineStart) append(' ');
          append(tok.text);
          newline(level);
        }
        prev = tok;
        continue;
      }

      if (tok.type === 'punct' && tok.text === '(') {
        const isSub = next && next.type === 'kw' && (next.upper === 'SELECT' || next.upper === 'SELECT DISTINCT' || next.upper === 'WITH');
        if (needSpaceBefore(tok)) append(' ');
        append('(');
        parenStack.push({ isSubquery: isSub, prevLevel: level });
        if (isSub) {
          level++;
          clauseStack.push('');
          newline(level);
        } else {
          clauseStack.push('');
        }
        prev = tok;
        unaryPending = false;
        continue;
      }

      if (tok.type === 'punct' && tok.text === ')') {
        const frame = parenStack.pop();
        if (clauseStack.length > 1) clauseStack.pop();
        if (frame?.isSubquery) {
          level = frame.prevLevel;
          newline(level);
        }
        append(')');
        prev = tok;
        unaryPending = false;
        continue;
      }

      if (tok.type === 'punct' && tok.text === ',') {
        append(',');
        if (COMMA_CLAUSES.has(curClause) && (!parenStack.length || parenStack[parenStack.length - 1].isSubquery)) {
          newline(level + 1);
        } else {
          append(' ');
          atLineStart = false;
        }
        prev = tok;
        unaryPending = false;
        continue;
      }

      if (tok.type === 'punct' && tok.text === '.') {
        append('.');
        prev = tok;
        unaryPending = false;
        continue;
      }

      if (tok.type === 'op' && (tok.text === '-' || tok.text === '+') && isUnarySign(prev)) {
        if (needSpaceBefore(tok)) append(' ');
        append(tok.text);
        unaryPending = true;
        prev = tok;
        continue;
      }

      if (tok.type === 'kw') {
        const up = tok.upper;
        const word = uppercase ? up : tok.text;

        if (up === 'BETWEEN') {
          betweenPending = true;
        }

        if (MAJOR_CLAUSES.has(up)) {
          const baseLvl = parenStack.filter((p) => p.isSubquery).length;
          level = baseLvl;
          clauseStack[clauseStack.length - 1] = up;
          if (!atLineStart && out.trim().length) newline(baseLvl);
          append(word);
          if (COMMA_CLAUSES.has(up) && !(next && next.type === 'op' && next.text === '*')) {
            // keep `SELECT *` or single-item short select cleaner unless followed by items
            if (up === 'SELECT' || up === 'SELECT DISTINCT' || up === 'SET') {
              // check if there is more than one comma item at current level; keep single short lines readable
              let hasComma = false;
              let depth = 0;
              for (let j = i + 1; j < merged.length; j++) {
                const nt = merged[j];
                if (nt.type === 'punct' && nt.text === '(') depth++;
                else if (nt.type === 'punct' && nt.text === ')') {
                  if (depth === 0) break;
                  depth--;
                } else if (depth === 0 && nt.type === 'kw' && (MAJOR_CLAUSES.has(nt.upper) || JOIN_CLAUSES.has(nt.upper))) {
                  break;
                } else if (depth === 0 && nt.type === 'punct' && nt.text === ',') {
                  hasComma = true;
                  break;
                }
              }
              if (hasComma) {
                newline(baseLvl + 1);
              }
            }
          }
          prev = tok;
          unaryPending = false;
          continue;
        }

        if (JOIN_CLAUSES.has(up)) {
          const baseLvl = parenStack.filter((p) => p.isSubquery).length;
          level = baseLvl;
          clauseStack[clauseStack.length - 1] = up;
          newline(baseLvl);
          append(word);
          prev = tok;
          unaryPending = false;
          continue;
        }

        if ((up === 'AND' || up === 'OR') && LOGICAL_CLAUSES.has(curClause) && (!parenStack.length || parenStack[parenStack.length - 1].isSubquery)) {
          if (up === 'AND' && betweenPending) {
            betweenPending = false;
            append(' ' + word);
          } else {
            newline(level + 1);
            append(word);
          }
          prev = tok;
          unaryPending = false;
          continue;
        }

        if (up === 'CASE') {
          if (needSpaceBefore(tok)) append(' ');
          append(word);
          caseStack.push(curLineLvl);
          prev = tok;
          unaryPending = false;
          continue;
        }
        if (up === 'WHEN' || up === 'ELSE') {
          const cBase = caseStack.length ? caseStack[caseStack.length - 1] : level;
          newline(cBase + 1);
          append(word);
          prev = tok;
          unaryPending = false;
          continue;
        }
        if (up === 'END') {
          const cBase = caseStack.length ? caseStack.pop() : Math.max(0, level - 1);
          newline(cBase);
          append(word);
          prev = tok;
          unaryPending = false;
          continue;
        }

        if (needSpaceBefore(tok)) append(' ');
        append(word);
        prev = tok;
        unaryPending = false;
        continue;
      }

      if (needSpaceBefore(tok)) append(' ');
      append(tok.text);
      prev = tok;
      unaryPending = false;
    }

    return out.replace(/[ \t]+$/gm, '').trim();
  }

  function formatSql(sql, opts = {}) {
    const text = String(sql ?? '');
    if (!text.trim()) return text;
    const indent = opts.indent || '  ';
    const uppercase = opts.uppercase !== false;

    // Preserve DELIMITER directives line-by-line while formatting normal SQL segments
    const lines = text.split('\n');
    const chunks = [];
    let buf = [];
    const flushBuf = () => {
      if (!buf.length) return;
      const body = buf.join('\n');
      buf = [];
      const tokens = tokenize(body);
      const stmts = [];
      let cur = [];
      for (const tok of tokens) {
        if (tok.type === 'punct' && tok.text === ';') {
          const s = formatStatement(cur, { indent, uppercase });
          if (s) stmts.push(s + ';');
          else if (stmts.length) stmts[stmts.length - 1] += '';
          cur = [];
        } else {
          cur.push(tok);
        }
      }
      if (cur.length) {
        const s = formatStatement(cur, { indent, uppercase });
        if (s) stmts.push(s);
      }
      if (stmts.length) chunks.push(stmts.join('\n\n'));
    };

    for (const line of lines) {
      if (/^\s*DELIMITER\b/i.test(line)) {
        flushBuf();
        chunks.push(line.trim());
      } else {
        buf.push(line);
      }
    }
    flushBuf();
    return chunks.join('\n\n');
  }

  if (typeof root !== 'undefined') root.formatSql = formatSql;
  if (typeof module !== 'undefined' && module.exports) module.exports = { formatSql };
})(typeof window !== 'undefined' ? window : globalThis);
