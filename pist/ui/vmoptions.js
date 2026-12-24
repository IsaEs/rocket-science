// The runner passes one trimmed, non-comment line as one JVM argument.
// Never split on spaces, unquote values, reorder, or deduplicate options.
const PistVmOptions = (() => {
  const memory = /^(-X(?:ms|mx|ss))([0-9]+[kKmMgGtT]?)$/;
  const property = /^-D([^=\s]+)=(.*)$/;
  const xxValue = /^-XX:([^=\s]+)=(.*)$/;
  const xxToggle = /^-XX:([+-])([^=\s]+)$/;
  const normalize = (text) => text.replace(/\r\n?|\n/g, "\n");
  function line(raw, eol) {
    const value = raw.trim();
    const row = { raw, eol, leading: raw.match(/^\s*/)[0], trailing: raw.match(/\s*$/)[0], changed: false };
    if (!value) return { ...row, kind: "blank" };
    if (value.startsWith("#")) return { ...row, kind: "comment" };
    let m;
    if ((m = value.match(memory))) return { ...row, kind: "memory", key: m[1], value: m[2] };
    if ((m = value.match(property))) return { ...row, kind: "property", key: m[1], value: m[2] };
    if ((m = value.match(xxToggle))) return { ...row, kind: "toggle", key: m[2], value: m[1] };
    if ((m = value.match(xxValue))) return { ...row, kind: "xx", key: m[1], value: m[2] };
    return { ...row, kind: "raw", value };
  }
  function parse(text) {
    const rows = [];
    let at = 0;
    for (const m of text.matchAll(/\r?\n/g)) {
      rows.push(line(text.slice(at, m.index), m[0]));
      at = m.index + m[0].length;
    }
    if (at < text.length) rows.push(line(text.slice(at), ""));
    return { rows, eol: rows.find((r) => r.eol)?.eol || "\n" };
  }
  const singleLine = (value) => !/[\r\n\0]/.test(value);
  function argument(row, index) {
    if (!row.changed) return row.raw;
    const fail = (msg) => { throw new Error(`Satır ${index + 1}: ${msg}`); };
    if (!singleLine(row.value || "")) fail("Bir satıra yalnız bir JVM seçeneği yazın.");
    if (["property", "xx", "toggle"].includes(row.kind) && !/^[^=\s\0]+$/.test(row.key)) fail("Geçerli bir seçenek adı yazın.");
    let result;
    switch (row.kind) {
      case "memory":
        if (!memory.test(row.key + row.value)) fail("Bellek miktarı ör. 512m, 2g.");
        result = row.key + row.value; break;
      case "property": result = `-D${row.key}=${row.value}`; break;
      case "xx": result = `-XX:${row.key}=${row.value}`; break;
      case "toggle": result = `-XX:${row.value}${row.key}`; break;
      default:
        if (!row.value?.trim() || row.value.trim().startsWith("#")) fail("JVM seçeneği boş olamaz. Yorumlar Dosya görünümünde düzenlenir.");
        result = row.value; break;
    }
    return row.leading + result + row.trailing;
  }
  function render(model) {
    return model.rows.map((row, i) => argument(row, i) + row.eol).join("");
  }
  function add(model, kind) {
    const last = model.rows.at(-1);
    if (last && !last.eol) last.eol = model.eol;
    const row = { raw: "", eol: model.eol, leading: "", trailing: "", changed: true, kind, key: "", value: "" };
    if (kind === "memory") row.key = "-Xmx";
    if (kind === "toggle") row.value = "+";
    model.rows.push(row);
    return row;
  }
  // Textareas normalize CRLF to LF. If unchanged, return exact original bytes;
  // otherwise keep the existing line-ending convention for raw edits.
  function rawEdit(original, input) {
    if (normalize(original) === normalize(input)) return original;
    const eol = parse(original).eol;
    return normalize(input).replace(/\n/g, eol);
  }
  const TYPES = {
    memory: "Bellek", property: "Sistem özelliği (-D)", xx: "JVM parametresi (-XX)", toggle: "JVM bayrağı (+/−)", raw: "Diğer seçenek",
  };
  function draw(container, model, el, onDirty) {
    const scroll = container.scrollTop;
    const entries = model.rows.map((row, i) => {
      if (["comment", "blank"].includes(row.kind)) {
        return el("div", { className: "vm-note" }, el("span", { textContent: String(i + 1) }), el("code", { textContent: row.kind === "blank" ? "(boş satır)" : row.raw }));
      }
      const id = `vm-${i}`;
      const update = (name, val) => { if (row[name] !== val) { row[name] = val; row.changed = true; onDirty(); } };
      const text = (name, label, placeholder) => {
        const input = el("input", { id: `${id}-${name}`, type: "text", value: row[name], placeholder, ariaLabel: `Satır ${i + 1} ${label}`, spellcheck: false, autocomplete: "off" });
        input.oninput = () => update(name, input.value);
        return input;
      };
      const select = (name, label, choices) => {
        const input = el("select", { id: `${id}-${name}`, ariaLabel: `Satır ${i + 1} ${label}` }, ...choices.map(([value, textContent]) => el("option", { value, textContent })));
        input.value = row[name];
        input.onchange = () => update(name, input.value);
        return input;
      };
      const key = row.kind === "memory" ? select("key", "bellek türü", [["-Xmx", "-Xmx (üst sınır)"], ["-Xms", "-Xms (başlangıç)"], ["-Xss", "-Xss (stack)"]])
        : row.kind === "raw" ? null : text("key", "seçenek adı", row.kind === "property" ? "spring.profiles.active" : "JVM parametresi");
      const val = row.kind === "toggle" ? select("value", "bayrak durumu", [["+", "+ Açık"], ["-", "− Kapalı"]]) : text("value", "seçenek değeri", row.kind === "memory" ? "512m" : row.kind === "raw" ? "-javaagent:…" : "Değer");
      const remove = el("button", { type: "button", className: "ghost danger", textContent: "Kaldır", ariaLabel: `Satır ${i + 1} kaldır` });
      remove.onclick = () => { model.rows.splice(i, 1); onDirty(); draw(container, model, el, onDirty); };
      return el("div", { className: "vm-option" }, el("span", { className: "vm-index", textContent: String(i + 1) }), el("div", { className: "vm-fields" },
        el("div", { className: "muted", textContent: TYPES[row.kind] }), el("div", { className: "vm-inputs" }, ...[key, val].filter(Boolean))), remove);
    });
    const kind = el("select", { ariaLabel: "Yeni JVM seçenek türü" }, ...Object.entries(TYPES).map(([value, textContent]) => el("option", { value, textContent })));
    kind.value = "property";
    const button = el("button", { type: "button", textContent: "+ Seçenek ekle" });
    button.onclick = () => { add(model, kind.value); onDirty(); draw(container, model, el, onDirty); container.querySelector(".vm-option:last-of-type input")?.focus(); container.scrollTop = container.scrollHeight; };
    container.replaceChildren(
      el("h4", { textContent: "JVM seçenekleri" }),
      el("p", { className: "muted", textContent: "Her satır tek JVM argümanıdır. Sıra, yinelenen seçenekler, tırnaklar ve yorumlar korunur. Yorumları Dosya görünümünde değiştirin. Kaydedilen seçenekler sonraki başlatmada etkinleşir; -Xmx yazılmazsa Pist 512m kullanır." }),
      ...entries,
      el("div", { className: "add" }, kind, button));
    container.scrollTop = scroll;
  }
  return { parse, render, add, rawEdit, normalize, draw };
})();
if (typeof module !== "undefined") module.exports = PistVmOptions;
