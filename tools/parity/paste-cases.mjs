// What record-paste.mjs records: documents, places in them, and what was on the clipboard. A place
// is `[n, chars]`: a character of the `n`th textblock.

/** Places to paste at: a document, the caret or selection in it. */
const PLACES = {
	empty: ["", [0, 0]],
	start: ["hello world", [0, 0]],
	word: ["hello world", [0, 3]],
	end: ["hello world", [0, 11]],
	blank: ["a\n\n&nbsp;\n\nb", [1, 0]],
	select: ["hello world", [0, 3], [0, 8]],
	across: ["one\n\ntwo\n\nthree", [0, 2], [2, 2]],
	item: ["- one\n- two\n- three", [1, 2]],
	itemstart: ["- one\n- two", [1, 0]],
	itemend: ["- one\n- two", [1, 3]],
	emptyitem: ["- one\n- \n- two", [1, 0]],
	ordered: ["1. one\n2. two", [1, 3]],
	task: ["- [ ] one\n- [x] two", [1, 3]],
	heading: ["## Title here", [0, 5]],
	headingstart: ["## Title", [0, 0]],
	quote: ["> quoted words", [0, 6]],
	cell: ["| A | B |\n| --- | --- |\n| cc | d |", [2, 1]],
	cellsel: ["| A | B |\n| --- | --- |\n| cc | dd |", [2, 0], [2, 2]],
	code: ["```js\nabcd\n```", [0, 2]],
	bold: ["a **bold word** b", [0, 5]],
	link: ["a [link words](https://x.com) b", [0, 5]],
	mixed: ["# T\n\nfirst\n\n- a\n- b\n\nlast", [1, 2], [3, 1]],
	all: ["# T\n\nfirst\n\n- a\n- b", "all"],
};

const HTML = {
	para: "<p>one</p>",
	paras: "<p>one</p><p>two</p><p>three</p>",
	inline: "plain <b>bold</b> <i>italic</i> <s>gone</s> <code>x()</code> <a href='https://x.com/p'>site</a>",
	heading: "<h1>Head</h1><p>body</p>",
	headings: "<h3>Three</h3><h6>Six</h6>",
	onlyheading: "<h2>only head</h2>",
	bullets: "<ul><li>alpha</li><li>beta</li></ul>",
	oneitem: "<ul><li>alpha</li></ul>",
	nested: "<ul><li>a<ul><li>a1</li><li>a2</li></ul></li><li>b</li></ul>",
	numbered: "<ol start='4'><li>four</li><li>five</li></ol>",
	check: "<ul data-type='taskList'><li data-type='taskItem' data-checked='true'><p>yes</p></li><li data-type='taskItem' data-checked='false'><p>no</p></li></ul>",
	quote: "<blockquote><p>q1</p><p>q2</p></blockquote>",
	quotelist: "<blockquote><ul><li>in quote</li></ul></blockquote>",
	code: "<pre><code class='language-py'>a = 1\nb = 2\n</code></pre>",
	rule: "<p>a</p><hr><p>b</p>",
	table: "<table><thead><tr><th>H1</th><th>H2</th></tr></thead><tbody><tr><td>x</td><td>y</td></tr></tbody></table>",
	noheader: "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>",
	span: "<table><tr><th colspan='2'>wide</th></tr><tr><td>a</td><td>b</td></tr></table>",
	cells: "<tr><td>one</td><td>two</td></tr>",
	breaks: "<p>a<br>b<br></p><p><br></p><p>c</p>",
	trailing: "text<br>",
	images: "<p>pic <img src='https://x.invalid/a.png' alt='A'> here</p><img src='data:image/png;base64,AA'>",
	styled: "<p><span style='color:red;font-size:40px;background:blue'>red</span> <span style='font-weight:bold'>b</span> <span style='font-style:italic'>i</span> <span style='text-decoration:line-through'>s</span> <span style='text-decoration: underline'>u</span></p>",
	unbold: "<b><span style='font-weight:400'>not bold</span></b> <b style='font-weight:normal'>either</b> <i style='font-style:normal'>up</i>",
	scripts: "<html><head><title>t</title><style>p{color:red}</style></head><body><script>alert(1)</script><!-- c --><p onclick='x()'>safe</p></body></html>",
	javascript: "<p><a href='javascript:alert(1)'>bad</a> <a href=' JavaScript:x'>bad2</a> <a href='data:text/html,x'>data</a> <a href='vbscript:x'>vb</a> <a href='mailto:a@b.co'>mail</a> <a href='/relative'>rel</a> <a href='#frag'>frag</a> <a href='foo:bar'>foo</a> <a href=''>none</a> <a>no</a></p>",
	entities: "<p>&amp;lt; &lt;tag&gt; &quot;q&quot; &nbsp;x&nbsp; &copy; &#8364; &#x1F600; &#150; &unknown; &amp</p>",
	rtl: "<p dir='rtl'>שלום <b>עולם</b> مرحبا</p>",
	spaces: "<p>  lots   of\n   space  </p>\n\n<p> next </p>",
	divs: "<div><div>one</div><div><br></div><div>two <span>three</span></div></div>",
	mixedblocks: "<div>loose<p>para</p>after</div>",
	deep: "<div><blockquote><ul><li><p><b><i>deep</i></b></p></li></ul></blockquote></div>",
	pre: "<pre>  keep   these\n\n  lines</pre>",
	whitespace: "<div style='white-space: pre-wrap'>a   b\nc</div>",
	lonely: "<li>loose item</li>",
	listinlist: "<ul><li>a</li><ul><li>under</li></ul></ul>",
	liparas: "<ul><li><p>one</p><p>two</p></li></ul>",
	listheading: "<ul><li><h2>head in item</h2></li></ul>",
	listcode: "<ul><li><pre>x</pre></li></ul>",
	cellblocks: "<table><tr><td><p>a</p><p>b</p></td><td><ul><li>c</li></ul></td></tr></table>",
	// What programs put on the clipboard.
	browser: "<meta charset='utf-8'><h2 style='color: rgb(0, 0, 0); font-family: Times;'>Article</h2><p style='margin: 0px;'>Some <a href='https://example.com/' style='color: blue;'>linked</a>&nbsp;text<span>&nbsp;</span>here.</p>",
	gdocs: "<meta charset='utf-8'><b style='font-weight:normal;' id='docs-internal-guid-1'><h1 dir='ltr'><span style='font-weight:400;'>Doc title</span></h1><p dir='ltr'><span style='font-weight:700;'>Bold</span><span style='font-weight:400;'> and </span><span style='font-style:italic;font-weight:400;'>italic</span></p><ul><li dir='ltr' aria-level='1'><p dir='ltr' role='presentation'><span>item one</span></p></li><ul><li dir='ltr' aria-level='2'><p><span>sub</span></p></li></ul></ul><br><div dir='ltr'><table><colgroup><col width='100'/></colgroup><tbody><tr><td><p><span>cell</span></p></td></tr></tbody></table></div></b><br class='Apple-interchange-newline'>",
	word: "<html xmlns:o='urn:schemas-microsoft-com:office:office'><head><meta charset=utf-8><style><!-- p.MsoNormal {margin:0cm; font-weight:bold} .b {font-weight:bold} --></style></head><body lang=EN-US><!--StartFragment--><h1><a name='_Toc1'></a>Heading<o:p></o:p></h1><p class=MsoNormal><b>Strong</b> words <span class=b>classed</span><o:p></o:p></p><p class=MsoListParagraphCxSpFirst style='text-indent:-18.0pt;mso-list:l0 level1 lfo1'><![if !supportLists]><span style='font-family:Symbol'>·<span style='font:7.0pt \"Times\"'>&nbsp;&nbsp;&nbsp;</span></span><![endif]>bullet<o:p></o:p></p><!--EndFragment--></body></html>",
	notion: "<meta charset='utf-8'><!-- notionvc: abc --><h3>Notion head</h3>\n<ul>\n<li><input type='checkbox' checked> todo</li>\n<li>plain</li>\n</ul>\n<p><strong>strong</strong> <code>code</code></p>\n<pre><code class='language-js'>let a</code></pre>",
	pages: "<!DOCTYPE HTML PUBLIC><html><head><meta http-equiv='Content-Type' content='text/html; charset=utf-8'><style type='text/css'>p.p1 {margin: 0.0px; font: 11.0px 'Helvetica Neue'} span.s1 {font-weight: bold}</style></head><body><p class='p1'><span class='s1'>Pages</span> text</p><p class='p2'><br></p><ul class='ul1'><li class='li1'>dash</li></ul></body></html>",
	vscode: "<meta charset='utf-8'><div style='color: #d4d4d4;background-color: #1e1e1e;font-family: Menlo, monospace;font-weight: normal;font-size: 12px;line-height: 18px;white-space: pre;'><div><span style='color: #569cd6;'>const</span><span style='color: #d4d4d4;'> x = </span><span style='color: #b5cea8;'>1</span></div><br><div><span style='color: #d4d4d4;'>  y()</span></div></div>",
	slack: "<span data-stringify-type='paragraph-break'>hi</span><br><b data-stringify-type='bold'>there</b><ul data-stringify-type='unordered-list' class='p-rich_text_list'><li data-stringify-indent='0'>pt</li></ul>",
	github: "<div class='markdown-body'><h2 dir='auto'><a class='anchor' href='#x'></a>Title</h2><ul class='contains-task-list'><li class='task-list-item'><input type='checkbox' disabled=''> open</li></ul><div class='highlight'><pre><span class='pl-k'>fn</span> main() {}\n</pre></div></div>",
};

/** What plain text does: Markdown-looking words, addresses, lists typed out. */
const TEXT = {
	words: "some words",
	lines: "one\ntwo",
	blanks: "one\n\n\ntwo\n",
	crlf: "one\r\ntwo\rthree",
	tabs: "\ta\tb  c ",
	bold: "a **bold** b",
	boldunder: "a __bold__ b",
	boldstart: "**bold**",
	boldinword: "a**no**b and **yes**.",
	italic: "a *it* and _em_ b",
	strike: "a ~~gone~~ b",
	code: "a `x = 1` b ``no`` `",
	allmarks: "**a** *b* ~~c~~ `d` **e *f* g** `**h**`",
	spaced: "** a ** and *b *",
	twolines: "**a**\n**b** *c*",
	address: "https://x.com/path?q=1#h",
	addressin: "see https://x.com. and (http://a.org/b) now",
	bare: "go to example.com/x, or www.test.io!",
	email: "mail bob@example.com please",
	notlinks: "file.txt 1.2.3.4 localhost e.g. v2.0 a@b README.md",
	scheme: "mailto:a@b.co ftp://f.org/x javascript:alert(1) foo:bar",
	numbered: "1. one\n2. two\n3. three",
	lettered: "a) x\nb) y",
	later: "3. three\n4. four",
	wrong: "1. one\n3. three",
	bulletish: "- a\n- b",
	headingish: "# not a heading",
	htmlish: "<p>x</p> &amp;",
	nul: "a\u0000b\u0001c",
	rtl: "שלום עולם\nمرحبا",
};

export const cases = [];
const place = (name) => {
	const [doc, at, to] = PLACES[name];
	return at === "all" ? { in: doc, all: true } : { in: doc, at, ...(to ? { to } : {}) };
};
const add = (name, where, rest) => cases.push({ name, ...place(where), ...rest });

// Every HTML at a few places, a few at every place.
const common = ["empty", "word", "item", "heading", "cell"];
for (const [name, html] of Object.entries(HTML)) {
	for (const where of common) {
		add(`${name} at ${where}`, where, { html, text: "plain" });
	}
}
for (const name of ["para", "paras", "inline", "heading", "bullets", "nested", "numbered", "check", "quote", "code", "rule", "table", "onlyheading", "liparas", "cells", "breaks"]) {
	for (const where of Object.keys(PLACES)) {
		if (common.includes(where)) continue;
		add(`${name} at ${where}`, where, { html: HTML[name], text: "plain" });
	}
}
for (const [name, text] of Object.entries(TEXT)) {
	for (const where of ["empty", "word", "item", "select", "cell", "code", "heading", "bold", "link"]) {
		add(`text ${name} at ${where}`, where, { text });
	}
}
// Paste and match style: the plain text, whatever the HTML says.
for (const where of ["empty", "word", "item", "code"]) {
	add(`match style at ${where}`, where, { html: HTML.heading, text: "Head\nbody **b**", plain: true });
	add(`no plain text at ${where}`, where, { html: HTML.bullets, plain: true });
	add(`vscode with language at ${where}`, where, {
		html: HTML.vscode,
		text: "const x = 1\n\n  y()",
		vscode: '{"version":1,"isFromEmptySelection":false,"multicursorText":null,"mode":"typescript"}',
	});
}
for (const where of ["select", "bold", "link", "code", "cellsel", "heading"]) {
	add(`address over ${where}`, where, { text: "https://new.example/a" });
}
add("address over words", "select", { text: "www.example.com" });
add("address as html over words", "select", { html: "<a href='https://y.org'>https://y.org</a>", text: "https://y.org" });
add("broken", "word", { html: "<p>a<b>b<i>c</b>d</i></p><ul><li>x", text: "p" });
add("broken table", "word", { html: "<table><tr><td>a<td>b<tr><td>c</table>tail", text: "p" });
add("unclosed comment", "word", { html: "<p>a</p><!-- never", text: "p" });
add("attributes", "word", { html: "<p title='a>b'><a href=https://x.com/?a=1&amp;b=2 title=\"t'\">l</a></p>", text: "p" });
add("empty html", "word", { html: "", text: "kept" });
add("blank html", "word", { html: "<div></div>", text: "lost" });
add("nothing", "word", {});

// An item that does not begin with words: it is left empty and they follow the list.
for (const inner of ["<h2>h</h2>", "<pre>x</pre>", "<blockquote><p>q</p></blockquote>", "<hr>", "<ol><li>x</li></ol>"]) {
	add(`first item holds ${inner}`, "empty", { html: `<ul><li>${inner}</li><li>b</li></ul>`, text: "p" });
	add(`later item holds ${inner}`, "empty", { html: `<ul><li>a</li><li>${inner}</li></ul>`, text: "p" });
}
// Which words are addresses, and where each ends.
const ADDRESSES = [
	"a.io?", "-a.io", ".a.io.", "_x.com", "@_x.com", "_@__éx.com", ".https://a.io/p", "éhttps://a.io/p",
	"https://a.io/p@`-", "https://a.io/(a)[b]{c}<d> e", "(x.com/a)", "a.io:80&", "s3.a.io:80", "mailto:[",
	"http://%#h", "http://~#h\"", "localhost:3000/x", "http://localhost/x", "bob@localhost", "a..io",
	"x.com-y.io", "пример.рф", "🙂.com", "WWW.X.COM/A", "file:///etc", "sms:1 tel:+2",
];
for (const text of ADDRESSES) add(`address ${text}`, "empty", { text });
add("address over selected code", "code", { text: "https://new.example/a", all: false, to: [0, 4] });
add("rule across cells", "cell", { html: "<hr>", text: "p", at: [1, 9], to: [3, 0] });
add("words across cells", "cell", { text: "2. 1. ", at: [1, 8], to: [3, 0] });
add("stars after a line break", "empty", { html: "<p>x<br>\t**y**</p>", text: "p" });

add("words over a cell border", "cell", { text: "x", at: [2, 2], to: [3, 0] });
cases.push({ name: "copy a cell border", in: PLACES.cell[0], at: [2, 2], to: [3, 0], copy: "copy" });

// Copying out, and cutting.
const COPY = {
	words: ["hello **big** world", [0, 2], [0, 9]],
	paras: ["one\n\ntwo\n\nthree", [0, 1], [2, 2]],
	whole: ["one\n\ntwo", [0, 0], [1, 3]],
	heading: ["## Title\n\ntext", [0, 0], [1, 4]],
	inheading: ["## Title", [0, 1], [0, 4]],
	inlist: ["- one\n- two\n- three", [0, 1], [1, 2]],
	oneitem: ["- one\n- two", [1, 0], [1, 3]],
	items: ["- one\n- two\n- three", [0, 0], [2, 5]],
	nested: ["- a\n  - b\n  - c\n- d", [1, 0], [2, 1]],
	deepnested: ["- a\n  - b\n    - c\n- d", [2, 0], [2, 1]],
	ordered: ["3. a\n4. b\n5. c", [1, 0], [2, 1]],
	task: ["- [ ] a\n- [x] b", [0, 0], [1, 1]],
	quote: ["> a\n> \n> b\n\nc", [0, 0], [2, 1]],
	inquote: ["> quoted", [0, 1], [0, 4]],
	code: ["```js\nab\ncd\n```", [0, 1], [0, 4]],
	codeall: ["a\n\n```js\nab\n```\n\nb", [0, 0], [2, 1]],
	rule: ["a\n\n---\n\nb", [0, 0], [1, 1]],
	table: ["| A | B |\n| --- | --- |\n| c | d |", [0, 0], [3, 1]],
	incell: ["| A | B |\n| --- | --- |\n| cell | d |", [2, 1], [2, 3]],
	cells: ["| A | B |\n| --- | --- |\n| c | d |", [2, 0], [3, 1]],
	rows: ["| A | B |\n| --- | --- |\n| c | d |", [1, 0], [2, 1]],
	intotable: ["before\n\n| A |\n| --- |\n| c |\n\nafter", [0, 2], [3, 2]],
	link: ["a [l<&\"k](https://x.com/?a=1&b=2 \"T&\") z", [0, 0], [0, 7]],
	marks: ["***a*** ~~`b`~~ [**c**](https://x.com)", [0, 0], [0, 5]],
	brk: ["a\\\nb", [0, 0], [0, 3]],
	blank: ["a\n\n&nbsp;\n\nb", [0, 0], [2, 1]],
};
for (const [name, [doc, at, to]] of Object.entries(COPY)) {
	cases.push({ name: `copy ${name}`, in: doc, at, to, copy: "copy" });
	cases.push({ name: `cut ${name}`, in: doc, at, to, copy: "cut" });
}
for (const name of ["words", "items", "table", "code"]) {
	cases.push({ name: `copy all ${name}`, in: COPY[name][0], all: true, copy: "copy" });
}

add("link with invisible separator", "empty", { html: "<a href=\"java&#x180e;script:abc\">bad</a>", text: "" });
add("link with zero width space", "empty", { html: "<a href=\"java&#x200b;script:abc\">bad</a>", text: "" });
add("link with line feed", "empty", { html: "<a href=\"java&#10;script:abc\">bad</a>", text: "" });
add("link with nonletter start", "empty", { html: "<a href=\"+abc:x\">plus</a>", text: "" });
add("roman numerals", "empty", { text: "IV. four\nV. five" });
add("alphabetic list", "word", { text: "a. first\nb. second" });
add("nested css", "empty", { html: "<style>/* mail */div .bold { font-weight: bold }</style><div><span class='bold'>bold</span></div>" });
