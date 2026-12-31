// Runs scripts in mongosh for `shell.rs`.
globalThis.__mqlens = {
  reads(code) {
    try {
      new (require('vm').Script)(code);
      return true;
    } catch (e) {
      return false;
    }
  },

  // `script` with each top-level value printed, as typing it into the shell
  // does, and the last one kept. What this cannot tell apart stays as it is.
  // With `at`, only the statement there, or the one before.
  echoing(script, at) {
    const blank = '(?:\\s|//.*|/\\*[^]*?\\*/)*';
    const command = /^\s*(use|show)[ \t]+([\w$-][^\s;]*)(?:[ \t]+([\w$-][^\s;]*))?[\s;]*$/;
    // What goes on with the statement before it. After a `;` only `else` does.
    const goesOn = new RegExp('^' + blank + '(?:(?!/[/*]|\\+\\+|--)[.?:,()[\\]}+\\-*/%=&|^<>`]|(?:else|in|instanceof)\\b)');
    const orElse = new RegExp('^' + blank + 'else\\b');
    const named = new RegExp('^' + blank + '(?:(?:async\\s+)?function|class)\\b');
    const until = Date.now() + 1000;
    const pieces = [];
    for (let from = 0, end = 0; from < script.length; from = end) {
      for (let whole = false; !whole && end < script.length; ) {
        const next = script.slice(end).search(/[\n;]/);
        // A list of thousands of lines is not worth the time.
        end = next < 0 || Date.now() > until ? script.length : end + next + 1;
        const piece = script.slice(from, end);
        const more = piece.endsWith(';') ? orElse : goesOn;
        // Only in a comment can the `#` be read.
        whole = command.test(piece) || (!more.test(script.slice(end)) && this.reads('(async()=>{' + piece + '\n})')
          && !this.reads('(async()=>{' + piece + '#\n})'));
      }
      const piece = script.slice(from, end);
      const [, name, ...words] = command.exec(piece) || [];
      const value = piece.replace(/[\s;]+$/, '');
      const start = from + piece.search(/\S|$/);
      pieces.push({
        start,
        end: from + value.length,
        code: name ? 'print(' + name + '(' + words.filter(Boolean).map((word) => JSON.stringify(word)) + '));\n' : piece,
        value: !name && !named.test(value) && this.reads('(async()=>(' + value + '\n))') ? value : null,
        blank: new RegExp('^' + blank + ';?$').test(piece),
      });
    }
    if (at !== null) {
      const some = pieces.filter(({ blank }) => !blank);
      const one = some.find(({ start, end }) => start <= at && at < end)
        ?? some.findLast(({ start }) => start <= at) ?? some[0];
      pieces.splice(0, pieces.length, ...(one ? [one] : []));
    }
    // What runs, by its first line.
    const [first, ...rest] = (at === null ? script : pieces.map(({ code }) => code).join('')).trim().split('\n');
    process.stdout.write('> ' + first.slice(0, 200) + (rest.length ? ' …' : '') + '\n');
    let last = pieces.length - 1;
    while (last > 0 && pieces[last].blank) last--;
    const echoing = pieces.map(({ code, value }, i) => {
      if (value === null) return code;
      return i === last
        // `load` reads through a cursor that a script ends with.
        ? '__mqlens.value = (' + value + '\n); undefined;\n'
        : '{ const __value = (' + value + '\n); if (__value !== undefined) print(__value); }\n';
    }).join('');
    // Its mistakes are told as they are in the script.
    return this.reads('(async()=>{' + echoing + '\n})') ? echoing : pieces.map(({ code }) => code).join('');
  },

  // The documents in `value`, or null if it is something else.
  documents(value) {
    const plain = (one) => one !== null && typeof one === 'object' && one.constructor?.name === 'Object';
    const texts = [];
    let size = 0, more = false;
    const add = (one) => {
      if (texts.length === 200 || size > 32e6) return (more = true);
      texts.push(EJSON.stringify(one, { relaxed: false }));
      size += texts[texts.length - 1].length;
      return false;
    };
    if (['Cursor', 'AggregationCursor'].includes(value?.constructor?.name)) {
      while (value.hasNext()) if (add(value.next())) break;
    } else if (plain(value)) add(value);
    else if (Array.isArray(value) && value.length && value.every(plain)) value.some(add);
    else return null;
    return '"documents":[' + texts.join() + '],"more":' + more + ',';
  },

  // Runs the script in the file `path`, and leaves there what came of it. With
  // a `mark`, that is told in lines that start with it, and the file goes as
  // soon as the script starts: nobody could take it away later.
  run(path, at, mark) {
    const fs = require('fs'), leave = [quit, exit], left = new Error('quit');
    let found = null, failed = true;
    this.value = undefined;
    // They would end the shell and not just the script.
    quit = exit = () => { throw left };
    try {
      const code = this.echoing(fs.readFileSync(path, 'utf8'), at);
      const goes = mark && this.reads('(async()=>{' + code + '\n})');
      this.starts = () => fs.rmSync(path);
      fs.writeFileSync(path, (goes ? '__mqlens.starts();' : '') + code);
      load(path);
      found = this.documents(this.value);
      if (found === null && this.value !== undefined) print(this.value);
      failed = false;
    } catch (e) {
      failed = e !== left;
      // It wraps the mistake of a script that ends too early.
      if (failed) throw e?.constructor?.name === 'Recoverable' ? e.err : e;
    } finally {
      [quit, exit] = leave;
      const left = '{' + (found ?? '') + '"failed":' + failed + ',"database":' + JSON.stringify(db.getName()) + '}';
      if (mark) {
        fs.rmSync(path, { force: true });
        const lines = Buffer.from(left).toString('base64').match(/.{1,16384}/g);
        for (const line of lines) process.stdout.write(mark + line + '\n');
      } else fs.writeFileSync(path, left);
    }
  },
};
