const els = {
  txtTitle: document.getElementById("txt-title"),
  moduleBadge: document.getElementById("module-badge"),
  terminalBadge: document.getElementById("terminal-badge"),
  btnSettings: document.getElementById("btn-settings"),
  btnClose: document.getElementById("btn-close"),
  listView: document.getElementById("list-view"),
  unlinkedBanner: document.getElementById("unlinked-banner"),
  txtUnlinkedBanner: document.getElementById("txt-unlinked-banner"),
  btnUnlinkedSettings: document.getElementById("btn-unlinked-settings"),
  filterInput: document.getElementById("filter-input"),
  itemsList: document.getElementById("items-list"),
  txtShortcuts: document.getElementById("txt-shortcuts"),
  editorView: document.getElementById("editor-view"),
  lblGoalCmd: document.getElementById("lbl-goal-cmd"),
  lblGoalName: document.getElementById("lbl-goal-name"),
  inpCmd: document.getElementById("inp-cmd"),
  inpName: document.getElementById("inp-name"),
  lblAliases: document.getElementById("lbl-aliases"),
  macroChips: document.getElementById("macro-chips"),
  lblPreview: document.getElementById("lbl-preview"),
  previewCmd: document.getElementById("preview-cmd"),
  btnEdRun: document.getElementById("btn-ed-run"),
  btnEdDebug: document.getElementById("btn-ed-debug"),
  btnEdConfig: document.getElementById("btn-ed-config"),
  btnEdSave: document.getElementById("btn-ed-save"),
  btnEdCancel: document.getElementById("btn-ed-cancel"),
};

let state = null;
let visibleEntries = [];
let activeIdx = 0;
let editingGoalIndex = null;

function applyTheme(theme) {
  if (!theme?.vars) return;
  for (const [k, v] of Object.entries(theme.vars)) {
    document.documentElement.style.setProperty(k, String(v));
  }
}

applyTheme(window.openidea?.theme);
window.openidea?.onThemeChange?.(applyTheme);

function send(msg) {
  window.openidea?.postMessage?.(JSON.stringify(msg));
}

function closePopup() {
  window.openidea?.dialog?.close?.();
}

function expandPreview(raw) {
  if (!state) return raw;
  let out = String(raw || "").trim();
  for (const a of state.aliases || []) {
    if (a.from) out = out.replaceAll(a.from, a.to || "");
  }
  const t = state.testTarget;
  const cls = t?.className || "<Class>";
  const fullCls = t?.fullClassName || "<package.Class>";
  const clsMethod = t?.methodName ? `${cls}#${t.methodName}` : cls;
  const fullMethod = t?.methodName ? `${fullCls}#${t.methodName}` : fullCls;
  return out
    .replaceAll("$moduleName$", state.moduleTitle || "")
    .replaceAll("$modules$", state.allModuleNames || "")
    .replaceAll("$version$", state.moduleVersion || "")
    .replaceAll("$classWithMethod$", clsMethod)
    .replaceAll("$fullClassWithMethod$", fullMethod)
    .replaceAll("$fullClass$", fullCls)
    .replaceAll("$class$", cls);
}

function buildEntries(filterText) {
  if (!state) return [];
  const s = state.strings;
  const q = filterText.trim().toLowerCase();
  const out = [];

  const matches = (label, sub = "") =>
    !q || label.toLowerCase().includes(q) || sub.toLowerCase().includes(q);

  if (state.testTarget) {
    const labelSuffix = state.testTarget.methodName
      ? `${state.testTarget.className}#${state.testTarget.methodName}`
      : state.testTarget.className;
    if (matches(s.runTestFile, labelSuffix)) {
      out.push({ section: s.sectionTest, kind: "test", debug: false, label: `${s.runTestFile} (${labelSuffix})`, sub: state.testTarget.fullClassName });
    }
    if (matches(s.debugTestFile, labelSuffix)) {
      out.push({ section: s.sectionTest, kind: "test", debug: true, label: `${s.debugTestFile} (${labelSuffix})`, sub: state.testTarget.fullClassName });
    }
  }

  for (const [idx, g] of (state.goals || []).entries()) {
    const label = g.name && g.name !== g.commandLine ? g.name : g.commandLine;
    const sub = g.name && g.name !== g.commandLine ? g.commandLine : "";
    if (matches(label, g.commandLine)) {
      out.push({
        section: s.sectionGoals,
        kind: "goal",
        goalIndex: idx,
        commandLine: g.commandLine,
        name: g.name || "",
        label,
        sub,
        deletable: true,
      });
    }
  }

  for (const pg of state.pluginGoals || []) {
    if (matches(pg.name, pg.commandLine)) {
      out.push({
        section: s.sectionPluginGoals,
        kind: "goal",
        commandLine: pg.commandLine,
        name: pg.name,
        label: pg.name,
        sub: pg.matchedPlugin ? `[${pg.matchedPlugin}]` : pg.commandLine,
      });
    }
  }

  for (const p of state.plugins || []) {
    const prefix = p.prefix || p.artifactId;
    for (const g of p.goals || []) {
      const cmd = `${prefix}:${g}`;
      if (matches(cmd, p.artifactId)) {
        out.push({
          section: s.sectionPlugins,
          kind: "goal",
          commandLine: cmd,
          name: cmd,
          label: cmd,
          sub: p.version ? `${p.artifactId}:${p.version}` : p.artifactId,
        });
      }
    }
  }

  const actions = [
    { kind: "newGoal", label: s.newGoal, sub: "" },
    { kind: "reimport", label: s.reimport, sub: "mvn reload" },
    { kind: "openTerminal", label: s.openTerminal, sub: state.moduleDir || "" },
    { kind: "openSettings", label: s.openSettings, sub: "" },
  ];
  for (const act of actions) {
    if (matches(act.label, act.sub)) {
      out.push({ section: s.sectionActions, ...act });
    }
  }

  return out;
}

function renderList() {
  visibleEntries = buildEntries(els.filterInput.value);
  if (activeIdx >= visibleEntries.length) activeIdx = Math.max(0, visibleEntries.length - 1);
  els.itemsList.innerHTML = "";

  if (visibleEntries.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty";
    empty.textContent = state?.strings?.noMatchingGoals || "No matching goals.";
    els.itemsList.appendChild(empty);
    return;
  }

  let lastSection = null;
  visibleEntries.forEach((entry, idx) => {
    if (entry.section !== lastSection) {
      lastSection = entry.section;
      const hdr = document.createElement("div");
      hdr.className = "section-hdr";
      hdr.textContent = entry.section;
      els.itemsList.appendChild(hdr);
    }

    const row = document.createElement("div");
    row.className = idx === activeIdx ? "item-row active" : "item-row";
    row.role = "option";
    row.ariaSelected = String(idx === activeIdx);

    const main = document.createElement("div");
    main.className = "item-main";
    const lbl = document.createElement("span");
    lbl.className = "item-label";
    lbl.textContent = entry.label;
    main.appendChild(lbl);
    if (entry.sub) {
      const sub = document.createElement("span");
      sub.className = "item-sub";
      sub.textContent = entry.sub;
      main.appendChild(sub);
    }
    row.appendChild(main);

    if (entry.kind === "goal") {
      const acts = document.createElement("div");
      acts.className = "item-acts";

      const editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "mini-btn";
      editBtn.textContent = "✎";
      editBtn.title = state.strings.editAndRun;
      editBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        openEditor(entry);
      });
      acts.appendChild(editBtn);

      const dbgBtn = document.createElement("button");
      dbgBtn.type = "button";
      dbgBtn.className = "mini-btn";
      dbgBtn.textContent = state.strings.debugAction;
      dbgBtn.disabled = state.hasLinkedModel === false;
      dbgBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        if (dbgBtn.disabled) return;
        executeEntry(entry, { debug: true });
      });
      acts.appendChild(dbgBtn);

      if (entry.deletable) {
        const upBtn = document.createElement("button");
        upBtn.type = "button";
        upBtn.className = "mini-btn";
        upBtn.textContent = "↑";
        upBtn.title = state.strings.moveUp || "Move Up";
        upBtn.disabled = entry.goalIndex <= 0;
        upBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          send({ op: "moveGoal", fromIndex: entry.goalIndex, toIndex: entry.goalIndex - 1 });
        });
        acts.appendChild(upBtn);

        const downBtn = document.createElement("button");
        downBtn.type = "button";
        downBtn.className = "mini-btn";
        downBtn.textContent = "↓";
        downBtn.title = state.strings.moveDown || "Move Down";
        downBtn.disabled = entry.goalIndex >= (state.goals?.length || 1) - 1;
        downBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          send({ op: "moveGoal", fromIndex: entry.goalIndex, toIndex: entry.goalIndex + 1 });
        });
        acts.appendChild(downBtn);

        const delBtn = document.createElement("button");
        delBtn.type = "button";
        delBtn.className = "mini-btn";
        delBtn.textContent = "×";
        delBtn.title = state.strings.deleteGoal;
        delBtn.addEventListener("click", (e) => {
          e.stopPropagation();
          send({ op: "deleteGoal", index: entry.goalIndex });
        });
        acts.appendChild(delBtn);
      }

      row.appendChild(acts);
    }

    row.addEventListener("click", () => {
      activeIdx = idx;
      executeEntry(entry, { debug: false });
    });

    els.itemsList.appendChild(row);
  });

  els.itemsList.querySelector(".item-row.active")?.scrollIntoView({ block: "nearest" });
}

function executeEntry(entry, { debug = false, saveConfiguration = false } = {}) {
  if (!entry) return;
  if (entry.kind === "test") {
    send({ op: "runTestFile", debug: debug || entry.debug });
    closePopup();
  } else if (entry.kind === "goal") {
    send({
      op: "runGoal",
      commandLine: entry.commandLine,
      name: entry.name || "",
      debug,
      saveConfiguration,
    });
    closePopup();
  } else if (entry.kind === "newGoal") {
    openEditor({ commandLine: "", name: "", goalIndex: null });
  } else if (entry.kind === "reimport") {
    send({ op: "reimport" });
    closePopup();
  } else if (entry.kind === "openTerminal") {
    send({ op: "openTerminal" });
    closePopup();
  } else if (entry.kind === "openSettings") {
    send({ op: "openSettings" });
    closePopup();
  }
}

function openEditor(entry) {
  editingGoalIndex = typeof entry?.goalIndex === "number" ? entry.goalIndex : null;
  els.inpCmd.value = entry?.commandLine || "";
  els.inpName.value = entry?.name || "";
  renderMacroChips();
  updatePreview();
  els.listView.classList.add("hidden");
  els.editorView.classList.remove("hidden");
  els.inpCmd.focus();
}

function closeEditor() {
  els.editorView.classList.add("hidden");
  els.listView.classList.remove("hidden");
  els.filterInput.focus();
}

function updatePreview() {
  els.previewCmd.textContent = expandPreview(els.inpCmd.value);
}

function renderMacroChips() {
  els.macroChips.innerHTML = "";
  const builtins = [
    "$moduleName$",
    "$class$",
    "$classWithMethod$",
    "$fullClass$",
    "$fullClassWithMethod$",
    "$modules$",
    "$version$",
  ];
  const customs = (state?.aliases || []).map((a) => a.from).filter(Boolean);
  for (const token of [...customs, ...builtins]) {
    const chip = document.createElement("button");
    chip.type = "button";
    chip.className = "chip";
    chip.textContent = token;
    chip.addEventListener("click", () => {
      const start = els.inpCmd.selectionStart ?? els.inpCmd.value.length;
      const end = els.inpCmd.selectionEnd ?? start;
      const v = els.inpCmd.value;
      const sep = start > 0 && v[start - 1] !== " " ? " " : "";
      els.inpCmd.value = v.slice(0, start) + sep + token + v.slice(end);
      els.inpCmd.focus();
      updatePreview();
    });
    els.macroChips.appendChild(chip);
  }
}

function applyState(payload) {
  state = payload;
  const s = state.strings;
  els.txtTitle.textContent = state.isRoot ? s.quickRunRootTitle : s.quickRunTitle;
  els.moduleBadge.textContent = state.moduleTitle || "";
  els.terminalBadge.textContent = `${s.terminalBadge}: ${state.terminalCommand || "mvn"}`;
  els.terminalBadge.classList.toggle("hidden", !state.runInTerminal);
  els.filterInput.placeholder = s.filterGoalsPlaceholder;
  els.txtShortcuts.textContent = s.shortcutsHint;
  els.lblGoalCmd.textContent = s.goalCmdLabel;
  els.lblGoalName.textContent = s.goalNameLabel;
  els.lblAliases.textContent = s.aliasesLabel;
  els.lblPreview.textContent = s.expandedPreview;
  els.btnEdRun.textContent = s.runAction;
  els.btnEdDebug.textContent = s.debugAction;
  els.btnEdConfig.textContent = s.createRunConfig;
  els.btnEdSave.textContent = s.saveGoal;
  els.btnEdCancel.textContent = s.cancel;

  const unlinked = payload.hasLinkedModel === false;
  if (els.unlinkedBanner) {
    els.unlinkedBanner.classList.toggle("hidden", !unlinked);
    if (unlinked) {
      els.txtUnlinkedBanner.textContent = payload.runInTerminal ? s.unlinkedTerminalHint : s.unlinkedBuiltinHint;
      els.btnUnlinkedSettings.textContent = s.openSettings;
      els.btnUnlinkedSettings.classList.toggle("hidden", Boolean(payload.runInTerminal));
    }
  }
  els.btnEdRun.disabled = unlinked && !payload.runInTerminal;
  els.btnEdDebug.disabled = unlinked;
  els.btnEdConfig.disabled = unlinked;

  renderList();
  if (els.editorView.classList.contains("hidden")) {
    els.filterInput.focus();
  }
}

els.filterInput.addEventListener("input", () => {
  activeIdx = 0;
  renderList();
});

els.inpCmd.addEventListener("input", updatePreview);

els.btnClose.addEventListener("click", closePopup);
els.btnSettings.addEventListener("click", () => {
  send({ op: "openSettings" });
  closePopup();
});
els.btnUnlinkedSettings?.addEventListener("click", () => {
  send({ op: "openSettings" });
  closePopup();
});

els.btnEdRun.addEventListener("click", () => {
  const cmd = els.inpCmd.value.trim();
  if (!cmd) return;
  send({ op: "runGoal", commandLine: cmd, name: els.inpName.value.trim(), debug: false, saveConfiguration: false });
  closePopup();
});
els.btnEdDebug.addEventListener("click", () => {
  const cmd = els.inpCmd.value.trim();
  if (!cmd) return;
  send({ op: "runGoal", commandLine: cmd, name: els.inpName.value.trim(), debug: true, saveConfiguration: false });
  closePopup();
});
els.btnEdConfig.addEventListener("click", () => {
  const cmd = els.inpCmd.value.trim();
  if (!cmd) return;
  send({ op: "runGoal", commandLine: cmd, name: els.inpName.value.trim(), debug: false, saveConfiguration: true });
  closePopup();
});
els.btnEdSave.addEventListener("click", () => {
  const cmd = els.inpCmd.value.trim();
  if (!cmd) return;
  send({ op: "saveGoal", commandLine: cmd, name: els.inpName.value.trim(), index: editingGoalIndex });
  closeEditor();
});
els.btnEdCancel.addEventListener("click", closeEditor);

window.addEventListener("keydown", (e) => {
  if (!els.editorView.classList.contains("hidden")) {
    if (e.key === "Escape") {
      e.preventDefault();
      closeEditor();
    } else if (e.key === "Enter") {
      e.preventDefault();
      els.btnEdRun.click();
    }
    return;
  }

  if (e.key === "Escape") {
    e.preventDefault();
    closePopup();
  } else if (e.key === "ArrowDown" && e.altKey) {
    e.preventDefault();
    const entry = visibleEntries[activeIdx];
    if (entry?.deletable && entry.goalIndex < (state?.goals?.length || 0) - 1) {
      activeIdx = Math.min(visibleEntries.length - 1, activeIdx + 1);
      send({ op: "moveGoal", fromIndex: entry.goalIndex, toIndex: entry.goalIndex + 1 });
    }
  } else if (e.key === "ArrowUp" && e.altKey) {
    e.preventDefault();
    const entry = visibleEntries[activeIdx];
    if (entry?.deletable && entry.goalIndex > 0) {
      activeIdx = Math.max(0, activeIdx - 1);
      send({ op: "moveGoal", fromIndex: entry.goalIndex, toIndex: entry.goalIndex - 1 });
    }
  } else if (e.key === "ArrowDown") {
    e.preventDefault();
    if (visibleEntries.length > 0) {
      activeIdx = (activeIdx + 1) % visibleEntries.length;
      renderList();
    }
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    if (visibleEntries.length > 0) {
      activeIdx = (activeIdx - 1 + visibleEntries.length) % visibleEntries.length;
      renderList();
    }
  } else if (e.key === "Enter") {
    e.preventDefault();
    const entry = visibleEntries[activeIdx];
    if (!entry) return;
    if ((e.ctrlKey || e.metaKey) && entry.kind === "goal") {
      openEditor(entry);
    } else {
      executeEntry(entry, { debug: e.shiftKey });
    }
  } else if (e.key === "Delete" && state?.enableDeleteKey) {
    const entry = visibleEntries[activeIdx];
    if (entry?.deletable) {
      e.preventDefault();
      send({ op: "deleteGoal", index: entry.goalIndex });
    }
  }
});

window.openidea?.onMessage?.((raw) => {
  try {
    const msg = JSON.parse(raw);
    if (msg.op === "init") {
      applyState(msg);
    }
  } catch {
    // ignore malformed host message
  }
});

send({ op: "ready" });
