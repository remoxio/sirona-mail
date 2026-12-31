// The page's side of the composer: runs in Chromium, answers through gpuiWeb with what page.rs calls a Report.
window.sirona = (() => {
    const editor = document.getElementById('editor');
    const tell = report => gpuiWeb(JSON.stringify(report));
    const BAR = 'margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex';
    const LINE = '<div><br></div>';
    // The styles of what is quoted, and the class they are kept under.
    let styles = '', scope = '', header = null;
    // The last selection in the text, and one kept for the AI's answer.
    let last = null, held = null;
    let checked = [], check = 0;

    // Someone else's HTML, parsed apart from the page so that nothing in it loads or runs before it is cleaned.
    const clean = html => {
        const doc = new DOMParser().parseFromString(html, 'text/html');
        const css = [...doc.querySelectorAll('style')].map(e => e.textContent).join('\n');
        doc.querySelectorAll('script,style,link,meta,base,title,iframe,frame,frameset,object,embed,noscript,template')
            .forEach(e => e.remove());
        doc.querySelectorAll('form').forEach(e => e.replaceWith(...e.childNodes));
        doc.querySelectorAll('*').forEach(e => {
            for (const { name, value } of [...e.attributes])
                if (/^(on.*|contenteditable|autofocus|tabindex)$/i.test(name) || /^\s*(javascript|vbscript):/i.test(value))
                    e.removeAttribute(name);
        });
        const comments = doc.createTreeWalker(doc, NodeFilter.SHOW_COMMENT), found = [];
        while (comments.nextNode()) found.push(comments.currentNode);
        found.forEach(e => e.remove());
        return { body: doc.body, css };
    };

    // Rules under a class, so that a mail's styles reach only its own quote, here and at whoever gets the reply.
    const scoped = css => {
        const under = selector => {
            const own = selector.trim().replace(/^(html\s*>?\s*body|html|body|:root)(?![\w-])/i, '');
            return own === selector.trim() ? `.${scope} ${own}` : `.${scope}${own}`;
        };
        const rule = r => {
            if (r instanceof CSSStyleRule)
                return `${r.selectorText.split(/,(?![^(\[]*[)\]])/).map(under).join(', ')} { ${r.style.cssText} }`;
            if (r instanceof CSSMediaRule) return `@media ${r.conditionText} { ${[...r.cssRules].map(rule).join('\n')} }`;
            return '';
        };
        const sheet = new CSSStyleSheet();
        sheet.replaceSync(css);
        return [...sheet.cssRules].map(rule).join('\n');
    };

    const show = css => {
        styles = css.replace(/<\//g, '<\\/').trim();
        const element = document.createElement('style');
        element.textContent = styles;
        document.head.append(element);
    };

    const quote = ({ header: said, html, cite }) => {
        const { body, css } = clean(html);
        scope = 'q' + Math.random().toString(36).slice(2, 9);
        if (css.trim()) show(scoped(css));
        const original = document.createElement('div');
        original.className = `${scope} ${body.className}`.trim();
        original.style.cssText = body.style.cssText;
        if (body.bgColor) original.style.backgroundColor ||= body.bgColor;
        original.append(...body.childNodes);
        header = document.createElement('div');
        said.forEach((line, at) => header.append(...(at ? [document.createElement('br')] : []), line));
        const parts = document.createDocumentFragment();
        const template = document.createElement('div');
        template.innerHTML = LINE + LINE;
        const [before, after] = template.children;
        let bar = original;
        if (cite) {
            bar = document.createElement('blockquote');
            bar.setAttribute('type', 'cite');
            bar.style.cssText = BAR;
            bar.append(original);
        }
        parts.append(before, header, after, bar);
        return parts;
    };

    const written = () => {
        const used = styles && (!scope || editor.querySelector('.' + scope));
        return (used ? `<style>${styles}</style>` : '') + editor.innerHTML;
    };
    // The message for those who read plain text: lines as seen, the quoted ones marked.
    const plain = root => {
        let out = '';
        const fresh = () => { if (out && !out.endsWith('\n')) out += '\n'; };
        const apart = () => { fresh(); if (out && !out.endsWith('\n\n')) out += '\n'; };
        const add = node => {
            if (node.nodeType === 3) {
                const kept = getComputedStyle(node.parentElement).whiteSpace.startsWith('pre');
                const text = kept ? node.data : node.data.replace(/[ \t\r\n]+/g, ' ');
                out += !kept && /(^|\s)$/.test(out) ? text.replace(/^ /, '') : text;
                return;
            }
            if (node.nodeType !== 1) return;
            const display = getComputedStyle(node).display;
            if (display === 'none') return;
            if (node.tagName === 'BR') { out += '\n'; return; }
            if (node.matches('blockquote[type=cite]')) {
                fresh();
                out += plain(node).trimEnd().split('\n').map(line => /^(>|$)/.test(line) ? '>' + line : '> ' + line).join('\n') + '\n';
                return;
            }
            if (display === 'table-cell') {
                if (node.previousElementSibling) out = out.trimEnd() + ' ';
                return node.childNodes.forEach(add);
            }
            const block = !display.startsWith('inline'), spaced = /^(P|H[1-6]|UL|OL)$/.test(node.tagName);
            if (block) spaced && !node.parentElement.closest('li') ? apart() : fresh();
            if (node.tagName === 'LI') {
                const list = node.parentElement;
                out += list.tagName === 'OL' ? `${[...list.children].indexOf(node) + (list.start || 1)}. ` : '- ';
            }
            node.childNodes.forEach(add);
            if (block) spaced && !node.parentElement.closest('li') ? apart() : fresh();
        };
        root.childNodes.forEach(add);
        return out.replaceAll('\u00a0', ' ');
    };
    // `settled`: put there by the app, not written.
    const body = (more = {}) => {
        clearTimeout(body.timer);
        body.timer = 0;
        tell({ kind: 'body', html: written(), text: plain(editor).trimEnd(), ...more });
    };

    const caret = () => {
        const selection = getSelection();
        if (!selection.rangeCount || !editor.contains(selection.anchorNode)) return;
        last = selection.getRangeAt(0).cloneRange();
        const at = selection.anchorNode.nodeType === 1 ? selection.anchorNode : selection.anchorNode.parentElement;
        const is = command => document.queryCommandState(command);
        tell({
            kind: 'caret', bold: is('bold'), italic: is('italic'), underline: is('underline'), strike: is('strikeThrough'),
            bullets: is('insertUnorderedList'), numbers: is('insertOrderedList'),
            link: at.closest('a[href]')?.getAttribute('href') ?? null, selected: selection.toString(),
        });
    };

    // The lines written here, not the quotes, tables and signature, each as its text with the nodes it is made of.
    const spell = () => {
        const walker = document.createTreeWalker(editor, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, node =>
            node === header || node.nodeType === 1 && node.matches('blockquote, table, .signature, a, code, pre' + (scope && `, .${scope}`))
                ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT);
        const lines = [];
        let line = null;
        while (walker.nextNode()) {
            const node = walker.currentNode;
            if (node.nodeType === 1) {
                if (node.tagName === 'BR' || !getComputedStyle(node).display.startsWith('inline')) line = null;
                continue;
            }
            const block = node.parentElement.closest('div, p, li, h1, h2, h3, h4, h5, h6');
            if (!line || line.block !== block) lines.push(line = { block, text: '', nodes: [] });
            line.nodes.push([line.text.length, node]);
            line.text += node.data;
        }
        checked = lines;
        tell({ kind: 'words', check: ++check, lines: lines.map(line => line.text) });
    };
    const mark = (number, wrong) => {
        if (number !== check) return;
        const ranges = wrong.flatMap((words, at) => words.map(([from, to]) => {
            const spot = offset => {
                const [start, node] = checked[at].nodes.findLast(([start]) => start <= offset);
                return [node, Math.min(offset - start, node.data.length)];
            };
            const range = document.createRange();
            range.setStart(...spot(from));
            range.setEnd(...spot(to));
            return range;
        }));
        CSS.highlights.set('misspelled', new Highlight(...ranges));
    };

    // Back where the text was last being written, when the page lost it.
    const back = () => {
        const selection = getSelection();
        if (selection.rangeCount && editor.contains(selection.anchorNode)) return;
        editor.focus();
        if (last && editor.contains(last.startContainer)) {
            selection.removeAllRanges();
            selection.addRange(last);
        }
    };
    // Colours as styles; the rest as tags, which every mail program knows.
    const exec = (command, value = null) => {
        back();
        document.execCommand('styleWithCSS', false, /color/i.test(command));
        document.execCommand(command, false, value);
        caret();
    };
    const insert = html => exec('insertHTML', html);

    const link = (href, shown) => {
        back();
        const selection = getSelection(), at = selection.anchorNode;
        const known = (at.nodeType === 1 ? at : at.parentElement).closest('a[href]');
        if (selection.isCollapsed && known) selection.selectAllChildren(known);
        if (!href) return exec('unlink');
        if (!selection.isCollapsed) return exec('createLink', href);
        const element = document.createElement('a');
        element.href = href;
        element.textContent = shown;
        insert(element.outerHTML);
    };

    const normal = html => clean(html).body.innerHTML;
    // This message's own, not one in what it answers.
    const signature = () => [...editor.querySelectorAll('.signature')]
        .find(e => !e.closest('blockquote, .original' + (scope && `, .${scope}`)));
    const quoted = () => header?.previousElementSibling
        ?? [...editor.children].find(e => e.matches('blockquote[type=cite], .original'));
    const place = html => {
        const old = signature(), next = normal(html), above = quoted();
        if (old) old.outerHTML = next;
        else if (next && above) above.insertAdjacentHTML('beforebegin', LINE + next);
        else if (next) editor.insertAdjacentHTML('beforeend', LINE + next);
        body({ settled: true });
    };
    // Another sender's in place of one still as inserted; a first one only over an untouched text.
    const sign = (old, next, untouched) => {
        if (old ? signature()?.outerHTML === normal(old) : untouched) place(next);
    };

    const top = () => {
        editor.focus();
        getSelection().collapse(editor.firstElementChild ?? editor, 0);
    };

    const open = ({ own, quoted, draft, font }) => {
        document.execCommand('defaultParagraphSeparator', false, 'div');
        editor.style.cssText = font;
        if (draft !== null) {
            const { body, css } = clean(draft);
            if (css.trim()) show(css);
            editor.append(...body.childNodes);
        } else {
            editor.append(...clean(own).body.childNodes);
            if (quoted) editor.append(quote(quoted));
        }
        if (!editor.firstChild) editor.innerHTML = LINE;
        top();
        body({ settled: true });
        spell();
    };

    editor.addEventListener('input', () => {
        clearTimeout(spell.timer);
        body.timer ||= setTimeout(body, 100);
        spell.timer = setTimeout(spell, 400);
    });
    document.addEventListener('selectionchange', () => {
        clearTimeout(caret.timer);
        caret.timer = setTimeout(caret, 30);
    });
    editor.addEventListener('paste', event => {
        const html = event.clipboardData.getData('text/html');
        if (!html) return;
        event.preventDefault();
        insert(clean(html).body.innerHTML);
    });
    editor.addEventListener('keydown', event => {
        if (event.key !== 'Tab' || event.ctrlKey || event.altKey) return;
        event.preventDefault();
        const listed = getSelection().anchorNode?.parentElement?.closest('li');
        if (listed) exec(event.shiftKey ? 'outdent' : 'indent');
        else if (!event.shiftKey) exec('insertText', '\t');
    });

    return {
        open, exec, insert, link, place, sign, spell, mark,
        // A moment for the keys still on their way.
        read: () => setTimeout(() => body({ asked: true }), 50),
        prepend: html => {
            top();
            // On lines of its own above a written one.
            insert(editor.firstElementChild?.textContent ? html + LINE : html);
        },
        hold: () => { held = last?.cloneRange(); },
        insertHeld: html => {
            if (held && editor.contains(held.startContainer)) {
                editor.focus();
                getSelection().removeAllRanges();
                getSelection().addRange(held);
            }
            insert(html);
        },
        font: css => { editor.style.cssText = css; },
        theme: (dark, background) => {
            document.body.className = dark ? 'dark' : '';
            document.documentElement.style.background = document.body.style.background = background;
        },
    };
})();
