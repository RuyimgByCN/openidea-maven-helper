const tabId = `tab-${Math.random().toString(36).slice(2, 10)}`;

const els = {
  radios: Array.from(document.querySelectorAll('input[name="viewMode"]')),
  txtModeConflicts: document.getElementById("txt-mode-conflicts"),
  txtModeList: document.getElementById("txt-mode-list"),
  txtModeTree: document.getElementById("txt-mode-tree"),
  badgeConflictCount: document.getElementById("badge-conflict-count"),
  searchInput: document.getElementById("search-input"),
  btnClearSearch: document.getElementById("btn-clear-search"),
  btnHistory: document.getElementById("btn-history"),
  historyMenu: document.getElementById("search-history"),
  wrapFilter: document.getElementById("wrap-filter"),
  chkFilter: document.getElementById("chk-filter"),
  txtFilter: document.getElementById("txt-filter"),
  chkGroupId: document.getElementById("chk-group-id"),
  txtGroupId: document.getElementById("txt-group-id"),
  chkSize: document.getElementById("chk-size"),
  txtSize: document.getElementById("txt-size"),
  chkHideTests: document.getElementById("chk-hide-tests"),
  txtHideTests: document.getElementById("txt-hide-tests"),
  btnExpandAll: document.getElementById("btn-expand-all"),
  btnCollapseAll: document.getElementById("btn-collapse-all"),
  btnRefresh: document.getElementById("btn-refresh"),
  btnReimport: document.getElementById("btn-reimport"),
  btnOpenTab: document.getElementById("btn-open-tab"),
  btnAskAgent: document.getElementById("btn-ask-agent"),
  btnSettings: document.getElementById("btn-settings"),
  statusPill: document.getElementById("status-pill"),
  txtStatus: document.getElementById("txt-status"),
  bannerStale: document.getElementById("banner-stale"),
  txtStaleBanner: document.getElementById("txt-stale-banner"),
  btnBannerRefresh: document.getElementById("btn-banner-refresh"),
  btnBannerReimport: document.getElementById("btn-banner-reimport"),
  bannerUnsynced: document.getElementById("banner-unsynced"),
  txtUnsyncedBanner: document.getElementById("txt-unsynced-banner"),
  btnUnsyncedReimport: document.getElementById("btn-unsynced-reimport"),
  paneLeft: document.getElementById("pane-left"),
  paneRight: document.getElementById("pane-right"),
  splitter: document.getElementById("splitter"),
  leftTree: document.getElementById("left-tree"),
  rightTree: document.getElementById("right-tree"),
  txtUsageTitle: document.getElementById("txt-usage-title"),
  usageTarget: document.getElementById("usage-target"),
  contextMenu: document.getElementById("context-menu"),
};

let snapshot = null;
let myPomPath = "";
let selectedLeftId = null;
let selectedRightId = null;
let leftExpanded = new Set();
let rightExpanded = new Set();
let pendingRevealLeftId = null;
let searchDebounce = null;
let flatLeftRows = [];
let flatRightRows = [];

function applyTheme(theme) {
  if (!theme?.vars) return;
  const root = document.documentElement;
  for (const [k, v] of Object.entries(theme.vars)) {
    root.style.setProperty(k, String(v));
  }
}

applyTheme(window.openidea?.theme);
window.openidea?.onThemeChange?.(applyTheme);

function send(msg) {
  window.openidea?.postMessage?.(
    JSON.stringify({ tabId, pomPath: myPomPath, ...msg }),
  );
}

function rememberTransientState() {
  const leftRow = flatLeftRows.find((r) => r.node.id === selectedLeftId);
  const selectedKey = leftRow ? gaKey(leftRow.node) : (snapshot?.selectedKey || null);
  send({
    op: "state",
    state: {
      version: 1,
      selectedLeftId,
      selectedRightId,
      selectedKey,
      leftExpanded: Array.from(leftExpanded).slice(0, 200),
    },
  });
}

function gaKey(node) {
  return `${node.groupId}:${node.artifactId}`;
}

function collectAllIds(nodes, out = new Set()) {
  for (const n of nodes || []) {
    if (n.children && n.children.length > 0) {
      out.add(n.id);
      collectAllIds(n.children, out);
    }
  }
  return out;
}

function findPathToNodeId(nodes, targetId, acc = []) {
  for (const n of nodes || []) {
    const next = [...acc, n.id];
    if (n.id === targetId) return next;
    const hit = findPathToNodeId(n.children, targetId, next);
    if (hit) return hit;
  }
  return null;
}

function updateLabels() {
  if (!snapshot) return;
  const s = snapshot.strings;
  els.txtModeConflicts.textContent = s.conflicts;
  els.txtModeList.textContent = s.allList;
  els.txtModeTree.textContent = s.allTree;
  els.searchInput.placeholder = s.searchPlaceholder;
  els.btnClearSearch.title = s.clearSearch;
  els.txtFilter.textContent = s.filter;
  els.txtGroupId.textContent = s.showGroupId;
  els.txtSize.textContent = s.showSize;
  els.txtHideTests.textContent = s.hideTestScope;
  els.btnExpandAll.textContent = s.expandAll;
  els.btnCollapseAll.textContent = s.collapseAll;
  els.btnRefresh.textContent = s.refreshUi;
  els.btnBannerRefresh.textContent = s.refreshUi;
  els.btnReimport.textContent = s.reimport;
  els.btnBannerReimport.textContent = s.reimport;
  els.btnUnsyncedReimport.textContent = s.reimport;
  if (els.btnOpenTab) els.btnOpenTab.textContent = s.openInTab;
  if (els.btnAskAgent) els.btnAskAgent.textContent = s.askAgent;
  els.btnSettings.title = s.openSettings;
  els.txtUsageTitle.textContent = s.usagePathsTitle;
  els.txtStaleBanner.textContent = s.staleHint;
  els.txtUnsyncedBanner.textContent = s.unsyncedBanner;
}

function renderToolbar() {
  if (!snapshot) return;
  const st = snapshot.state;
  const s = snapshot.strings;
  document.documentElement.style.setProperty("--mh-conflict", snapshot.conflictColor || "#e5534b");
  document.documentElement.style.setProperty("--mh-search-bg", snapshot.searchBackgroundColor || "#3b5b2a");

  for (const r of els.radios) {
    r.checked = r.value === st.viewMode;
  }
  els.chkFilter.checked = !!st.filterTree;
  const isTree = st.viewMode === "tree";
  els.chkFilter.disabled = !isTree;
  els.wrapFilter.classList.toggle("disabled", !isTree);

  els.chkGroupId.checked = !!st.showGroupId;
  els.chkSize.checked = !!st.showSize;
  els.chkHideTests.checked = !!st.hideTests;

  if (document.activeElement !== els.searchInput) {
    els.searchInput.value = st.search || "";
  }
  els.btnClearSearch.classList.toggle("hidden", !els.searchInput.value);

  const cc = snapshot.counts?.conflictCount || 0;
  els.badgeConflictCount.textContent = String(cc);
  els.badgeConflictCount.classList.toggle("hidden", cc === 0);

  if (cc === 0) {
    els.statusPill.className = "status-pill ok";
    els.txtStatus.textContent = `✔ ${s.noConflicts}`;
  } else {
    els.statusPill.className = "status-pill bad";
    els.txtStatus.textContent = `${cc} ${s.conflictsFound}`;
  }

  els.btnRefresh.classList.toggle("stale-dot", !!snapshot.stale);
  els.bannerStale.classList.toggle("hidden", !snapshot.stale);
  els.bannerUnsynced.classList.toggle("hidden", !!snapshot.synced);
  if (!snapshot.synced) {
    if (snapshot.unsyncedReason === "unlinkedAlternatePom") {
      els.txtUnsyncedBanner.textContent = s.unlinkedAlternatePomBanner;
      els.btnUnsyncedReimport.classList.add("hidden");
    } else if (snapshot.unsyncedReason === "unlinkedPom") {
      els.txtUnsyncedBanner.textContent = s.unlinkedPomBanner;
      els.btnUnsyncedReimport.classList.remove("hidden");
    } else {
      els.txtUnsyncedBanner.textContent = s.unsyncedBanner;
      els.btnUnsyncedReimport.classList.remove("hidden");
    }
  }

  renderHistoryMenu();
}

function renderHistoryMenu() {
  const hist = snapshot?.state?.searchHistory || [];
  els.historyMenu.innerHTML = "";
  if (hist.length === 0) {
    const empty = document.createElement("div");
    empty.className = "history-item";
    empty.style.opacity = "0.55";
    empty.textContent = "(empty)";
    els.historyMenu.appendChild(empty);
    return;
  }
  for (const q of hist) {
    const item = document.createElement("div");
    item.className = "history-item";
    item.textContent = q;
    item.addEventListener("mousedown", (e) => {
      e.preventDefault();
      els.historyMenu.classList.add("hidden");
      els.searchInput.value = q;
      send({ op: "setState", search: q, commitSearch: true });
    });
    els.historyMenu.appendChild(item);
  }
}

function formatNodeMainText(node, isLeftTreeMode) {
  const showGroup = snapshot?.state?.showGroupId;
  const name = showGroup && node.groupId ? `${node.groupId}:${node.artifactId}` : node.artifactId || node.groupId;
  const ver = node.requestedVersion || node.version;
  return ver ? `${name} : ${ver}` : name;
}

function formatLeftNodeNote(node) {
  const s = snapshot.strings;
  const parts = [];
  if (node.scope) parts.push(`(${node.scope})`);
  if (node.optional) parts.push(s.optionalBadge);
  if (snapshot.state.viewMode === "conflicts") {
    if (node.conflictingVersions?.length) {
      parts.push(`-> ${node.winningVersion} [${node.conflictingVersions.join(", ")}]`);
    } else if (node.winningVersion) {
      parts.push(`-> ${node.winningVersion}`);
    }
  } else if (node.status === "omittedForConflict" && node.winningVersion) {
    parts.push(`${s.conflictWith} ${node.winningVersion}`);
  } else if (node.status === "omittedForDuplicate") {
    parts.push(s.omittedDuplicate);
  } else if (node.status === "versionManaged") {
    parts.push(s.versionManaged);
  }
  return parts.join(" ");
}

function renderLeftTree() {
  els.leftTree.innerHTML = "";
  flatLeftRows = [];
  if (!snapshot) return;

  const items = snapshot.items || [];
  if (items.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.textContent =
      snapshot.state.viewMode === "conflicts"
        ? snapshot.strings.leftEmptyConflicts
        : snapshot.strings.leftEmptyDeps;
    els.leftTree.appendChild(empty);
    return;
  }

  // In Tree mode, expand root nodes on first render
  if (snapshot.state.viewMode === "tree" && leftExpanded.size === 0) {
    for (const root of items) {
      leftExpanded.add(root.id);
    }
  }

  if (pendingRevealLeftId) {
    const path = findPathToNodeId(items, pendingRevealLeftId);
    if (path) {
      for (const id of path.slice(0, -1)) leftExpanded.add(id);
      selectedLeftId = pendingRevealLeftId;
    }
    pendingRevealLeftId = null;
  }

  const walk = (nodes, depth) => {
    for (const node of nodes) {
      flatLeftRows.push({ node, depth });
      const hasChildren = (node.children?.length || 0) > 0;
      const expanded = leftExpanded.has(node.id);
      const row = document.createElement("div");
      row.className = "tree-row";
      row.dataset.id = node.id;
      row.style.paddingLeft = `${10 + depth * 16}px`;

      const isSelected =
        selectedLeftId === node.id ||
        (!selectedLeftId && snapshot.selectedKey === gaKey(node));
      if (isSelected) row.classList.add("selected");
      if (node.matchesSearch) row.classList.add("search-match");

      const chev = document.createElement("span");
      chev.className = hasChildren ? "chevron" : "chevron placeholder";
      chev.textContent = hasChildren ? (expanded ? "▾" : "▸") : "▸";
      chev.addEventListener("click", (e) => {
        e.stopPropagation();
        if (!hasChildren) return;
        if (leftExpanded.has(node.id)) leftExpanded.delete(node.id);
        else leftExpanded.add(node.id);
        renderLeftTree();
        rememberTransientState();
      });
      row.appendChild(chev);

      const main = document.createElement("span");
      main.className = node.isConflict ? "dep-main dep-conflict" : "dep-main";
      main.textContent = formatNodeMainText(node, snapshot.state.viewMode === "tree");
      row.appendChild(main);

      const noteText = formatLeftNodeNote(node);
      if (noteText) {
        const note = document.createElement("span");
        note.className = node.isConflict ? "dep-note dep-conflict" : "dep-note";
        note.textContent = noteText;
        row.appendChild(note);
      }

      if (snapshot.state.showSize && (node.deepSizeText || node.directSizeText)) {
        const sz = document.createElement("span");
        sz.className = "badge size";
        sz.textContent =
          node.deepSizeText && node.directSizeText && node.deepSizeText !== node.directSizeText
            ? `${node.deepSizeText} (${node.directSizeText})`
            : node.deepSizeText || node.directSizeText;
        row.appendChild(sz);
      }

      row.addEventListener("click", () => {
        selectedLeftId = node.id;
        renderLeftTree();
        rememberTransientState();
        send({ op: "selectKey", selectedKey: gaKey(node) });
      });

      row.addEventListener("dblclick", () => {
        if (hasChildren) {
          if (leftExpanded.has(node.id)) leftExpanded.delete(node.id);
          else leftExpanded.add(node.id);
          renderLeftTree();
          rememberTransientState();
        } else {
          send({
            op: "jumpToSource",
            groupId: node.groupId,
            artifactId: node.artifactId,
            rootDirectGroup: node.rootDirectGroup,
            rootDirectArtifact: node.rootDirectArtifact,
          });
        }
      });

      row.addEventListener("contextmenu", (e) => {
        e.preventDefault();
        selectedLeftId = node.id;
        renderLeftTree();
        rememberTransientState();
        openContextMenu(e.clientX, e.clientY, node, "left");
      });

      els.leftTree.appendChild(row);
      if (hasChildren && expanded) walk(node.children, depth + 1);
    }
  };

  walk(items, 0);

  if (selectedLeftId) {
    const active = els.leftTree.querySelector(`.tree-row.selected`);
    active?.scrollIntoView({ block: "nearest" });
  }
}

function renderRightTree() {
  els.rightTree.innerHTML = "";
  flatRightRows = [];
  if (!snapshot) return;

  els.usageTarget.textContent = snapshot.selectedKey || "";
  const usage = snapshot.usageTree || [];
  if (usage.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.textContent = snapshot.strings.usagePathsHint;
    els.rightTree.appendChild(empty);
    return;
  }

  if (rightExpanded.size === 0) {
    rightExpanded = collectAllIds(usage);
  }

  const walk = (nodes, depth) => {
    for (const node of nodes) {
      flatRightRows.push({ node, depth });
      const hasChildren = (node.children?.length || 0) > 0;
      const expanded = rightExpanded.has(node.id);
      const row = document.createElement("div");
      row.className = "tree-row";
      if (selectedRightId === node.id) row.classList.add("selected");
      row.style.paddingLeft = `${10 + depth * 16}px`;

      const chev = document.createElement("span");
      chev.className = hasChildren ? "chevron" : "chevron placeholder";
      chev.textContent = hasChildren ? (expanded ? "▾" : "▸") : "▸";
      chev.addEventListener("click", (e) => {
        e.stopPropagation();
        if (!hasChildren) return;
        if (rightExpanded.has(node.id)) rightExpanded.delete(node.id);
        else rightExpanded.add(node.id);
        renderRightTree();
      });
      row.appendChild(chev);

      const main = document.createElement("span");
      main.className = node.isConflict ? "dep-main dep-conflict" : "dep-main";
      const showGroup = snapshot.state.showGroupId;
      const name = showGroup ? `${node.groupId}:${node.artifactId}` : node.artifactId;
      const ver = node.requestedVersion || node.version;
      main.textContent = ver ? `${name} : ${ver}` : name;
      row.appendChild(main);

      if (node.scope) {
        const sc = document.createElement("span");
        sc.className = "dep-note";
        sc.textContent = `(${node.scope})`;
        row.appendChild(sc);
      }

      if (node.status === "omittedForConflict" && node.version && node.requestedVersion) {
        const note = document.createElement("span");
        note.className = "dep-note dep-conflict";
        note.textContent = `${snapshot.strings.conflictWith} ${node.version}`;
        row.appendChild(note);
      }

      if (node.isDirectDependency) {
        const badge = document.createElement("span");
        badge.className = "badge direct";
        badge.textContent = (snapshot.pomPath || "pom.xml").split("/").pop() || "pom.xml";
        row.appendChild(badge);
      }

      row.addEventListener("click", () => {
        selectedRightId = node.id;
        renderRightTree();
        rememberTransientState();
      });

      row.addEventListener("dblclick", () => {
        send({
          op: "jumpToSource",
          groupId: node.groupId,
          artifactId: node.artifactId,
          rootDirectGroup: node.rootDirectGroup,
          rootDirectArtifact: node.rootDirectArtifact,
        });
      });

      row.addEventListener("contextmenu", (e) => {
        e.preventDefault();
        selectedRightId = node.id;
        renderRightTree();
        rememberTransientState();
        openContextMenu(e.clientX, e.clientY, node, "right");
      });

      els.rightTree.appendChild(row);
      if (hasChildren && expanded) walk(node.children, depth + 1);
    }
  };

  walk(usage, 0);
}

function closeContextMenu() {
  els.contextMenu.classList.add("hidden");
  els.contextMenu.innerHTML = "";
}

async function getLiveDocument() {
  try {
    return await window.openidea?.document?.get?.();
  } catch {
    return null;
  }
}

function openContextMenu(x, y, node, side) {
  const s = snapshot.strings;
  els.contextMenu.innerHTML = "";
  const multiParentOnLeft = side === "left" && (node.directParentCount || 0) > 1;
  const canExclude =
    !multiParentOnLeft &&
    Boolean(node.rootDirectGroup && node.rootDirectArtifact) &&
    !(node.rootDirectGroup === node.groupId && node.rootDirectArtifact === node.artifactId);
  const canRemove = Boolean(node.rootDirectGroup && node.rootDirectArtifact);

  const addItem = (label, enabled, onClick) => {
    const btn = document.createElement("button");
    btn.className = "menu-item";
    btn.type = "button";
    btn.disabled = !enabled;
    btn.textContent = label;
    btn.addEventListener("click", () => {
      closeContextMenu();
      onClick();
    });
    els.contextMenu.appendChild(btn);
  };

  const addSep = () => {
    const sep = document.createElement("div");
    sep.className = "menu-sep";
    els.contextMenu.appendChild(sep);
  };

  if (side === "right") {
    addItem(s.jumpToLeftTree, Boolean(node.leftNodeId), () => {
      pendingRevealLeftId = node.leftNodeId;
      if (snapshot.state.viewMode !== "tree") {
        send({ op: "setState", viewMode: "tree" });
      } else {
        renderLeftTree();
      }
    });
  }

  addItem(s.jumpToSource, true, async () => {
    const doc = await getLiveDocument();
    send({
      op: "jumpToSource",
      groupId: node.groupId,
      artifactId: node.artifactId,
      rootDirectGroup: node.rootDirectGroup,
      rootDirectArtifact: node.rootDirectArtifact,
      pomXmlText: doc?.text || "",
    });
  });

  addSep();

  addItem(multiParentOnLeft ? (s.excludePickRight || s.exclude) : s.exclude, canExclude, async () => {
    const doc = await getLiveDocument();
    send({
      op: "exclude",
      groupId: node.groupId,
      artifactId: node.artifactId,
      rootDirectGroup: node.rootDirectGroup,
      rootDirectArtifact: node.rootDirectArtifact,
      docVersion: typeof doc?.version === "number" ? doc.version : null,
      pomXmlText: doc?.text || "",
    });
  });

  addItem(s.removeDependency, canRemove, async () => {
    const doc = await getLiveDocument();
    send({
      op: "removeDependency",
      groupId: node.rootDirectGroup || node.groupId,
      artifactId: node.rootDirectArtifact || node.artifactId,
      docVersion: typeof doc?.version === "number" ? doc.version : null,
      pomXmlText: doc?.text || "",
    });
  });

  addSep();

  addItem(s.copyCoordinates, true, () => {
    send({
      op: "copyCoordinates",
      groupId: node.groupId,
      artifactId: node.artifactId,
      version: node.requestedVersion || node.version || "",
    });
  });

  els.contextMenu.classList.remove("hidden");
  const rect = els.contextMenu.getBoundingClientRect();
  const left = Math.min(x, window.innerWidth - rect.width - 8);
  const top = Math.min(y, window.innerHeight - rect.height - 8);
  els.contextMenu.style.left = `${Math.max(4, left)}px`;
  els.contextMenu.style.top = `${Math.max(4, top)}px`;
}

window.addEventListener("click", (e) => {
  if (!els.contextMenu.contains(e.target)) closeContextMenu();
  if (!els.historyMenu.contains(e.target) && e.target !== els.btnHistory) {
    els.historyMenu.classList.add("hidden");
  }
});

// Toolbar events
for (const r of els.radios) {
  r.addEventListener("change", () => {
    if (r.checked) {
      selectedLeftId = null;
      send({ op: "setState", viewMode: r.value });
      rememberTransientState();
    }
  });
}

els.chkFilter.addEventListener("change", () => {
  send({ op: "setState", filterTree: els.chkFilter.checked });
});
els.chkGroupId.addEventListener("change", () => {
  send({ op: "setState", showGroupId: els.chkGroupId.checked });
});
els.chkSize.addEventListener("change", () => {
  send({ op: "setState", showSize: els.chkSize.checked });
});
els.chkHideTests.addEventListener("change", () => {
  selectedLeftId = null;
  send({ op: "setState", hideTests: els.chkHideTests.checked });
  rememberTransientState();
});

els.searchInput.addEventListener("input", () => {
  const val = els.searchInput.value;
  els.btnClearSearch.classList.toggle("hidden", !val);
  clearTimeout(searchDebounce);
  searchDebounce = setTimeout(() => {
    send({ op: "setState", search: val, commitSearch: false });
  }, 130);
});

els.searchInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    clearTimeout(searchDebounce);
    send({ op: "setState", search: els.searchInput.value, commitSearch: true });
    els.historyMenu.classList.add("hidden");
  } else if (e.key === "Escape" && els.searchInput.value) {
    els.searchInput.value = "";
    els.btnClearSearch.classList.add("hidden");
    send({ op: "setState", search: "", commitSearch: false });
  }
});

els.btnClearSearch.addEventListener("click", () => {
  els.searchInput.value = "";
  els.btnClearSearch.classList.add("hidden");
  send({ op: "setState", search: "", commitSearch: false });
  els.searchInput.focus();
});

els.btnHistory.addEventListener("click", () => {
  els.historyMenu.classList.toggle("hidden");
});

els.btnExpandAll.addEventListener("click", () => {
  if (!snapshot) return;
  leftExpanded = collectAllIds(snapshot.items);
  rightExpanded = collectAllIds(snapshot.usageTree);
  renderLeftTree();
  renderRightTree();
  rememberTransientState();
});

els.btnCollapseAll.addEventListener("click", () => {
  leftExpanded.clear();
  rightExpanded.clear();
  renderLeftTree();
  renderRightTree();
  rememberTransientState();
});

for (const btn of [els.btnRefresh, els.btnBannerRefresh]) {
  btn.addEventListener("click", () => send({ op: "refreshUi" }));
}
for (const btn of [els.btnReimport, els.btnBannerReimport, els.btnUnsyncedReimport]) {
  btn.addEventListener("click", () => send({ op: "reimport" }));
}
els.btnOpenTab?.addEventListener("click", () => send({ op: "openInTab" }));
els.btnAskAgent?.addEventListener("click", () => {
  const row = flatLeftRows.find(
    (r) => r.node.id === selectedLeftId || (!selectedLeftId && snapshot?.selectedKey === gaKey(r.node)),
  );
  const node = row?.node;
  send({
    op: "askAgentResolveConflict",
    groupId: node?.groupId || "",
    artifactId: node?.artifactId || "",
    version: node?.version || "",
  });
});
els.btnSettings.addEventListener("click", () => send({ op: "openSettings" }));

// Split pane dragging
let dragging = false;
els.splitter.addEventListener("mousedown", (e) => {
  e.preventDefault();
  dragging = true;
  els.splitter.classList.add("active");
});
window.addEventListener("mousemove", (e) => {
  if (!dragging) return;
  const pct = Math.max(20, Math.min(80, (e.clientX / Math.max(1, window.innerWidth)) * 100));
  els.paneLeft.style.flex = `0 0 ${pct}%`;
});
window.addEventListener("mouseup", () => {
  if (!dragging) return;
  dragging = false;
  els.splitter.classList.remove("active");
});

// Keyboard navigation in left tree
els.leftTree.addEventListener("keydown", (e) => {
  if (flatLeftRows.length === 0) return;
  const idx = flatLeftRows.findIndex(
    (r) => r.node.id === selectedLeftId || (!selectedLeftId && snapshot?.selectedKey === gaKey(r.node)),
  );
  if (e.key === "ArrowDown") {
    e.preventDefault();
    const next = flatLeftRows[Math.min(flatLeftRows.length - 1, idx + 1)];
    if (next) {
      selectedLeftId = next.node.id;
      renderLeftTree();
      send({ op: "selectKey", selectedKey: gaKey(next.node) });
      rememberTransientState();
    }
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    const prev = flatLeftRows[Math.max(0, idx - 1)];
    if (prev) {
      selectedLeftId = prev.node.id;
      renderLeftTree();
      send({ op: "selectKey", selectedKey: gaKey(prev.node) });
      rememberTransientState();
    }
  } else if (e.key === "ArrowRight" && idx >= 0) {
    const n = flatLeftRows[idx].node;
    if (n.children?.length && !leftExpanded.has(n.id)) {
      leftExpanded.add(n.id);
      renderLeftTree();
      rememberTransientState();
    }
  } else if (e.key === "ArrowLeft" && idx >= 0) {
    const n = flatLeftRows[idx].node;
    if (leftExpanded.has(n.id)) {
      leftExpanded.delete(n.id);
      renderLeftTree();
      rememberTransientState();
    }
  } else if (e.key === "Enter" && idx >= 0) {
    const n = flatLeftRows[idx].node;
    send({
      op: "jumpToSource",
      groupId: n.groupId,
      artifactId: n.artifactId,
      rootDirectGroup: n.rootDirectGroup,
      rootDirectArtifact: n.rootDirectArtifact,
    });
  }
});

// Host message listener (tab-isolated)
window.openidea?.onMessage?.(async (raw) => {
  try {
    const msg = JSON.parse(raw);
    if (msg.op === "snapshot" && msg.snapshot) {
      if (msg.tabId && msg.tabId !== tabId) return;
      if (msg.pomPath) myPomPath = msg.pomPath;
      snapshot = msg.snapshot;
      // Preserve or auto-expand right tree cleanly on selection change
      rightExpanded = collectAllIds(snapshot.usageTree);
      updateLabels();
      renderToolbar();
      renderLeftTree();
      renderRightTree();
    } else if (msg.op === "applyDocumentEdit") {
      if (msg.tabId && msg.tabId !== tabId) return;
      if (window.openidea?.document?.edit) {
        await window.openidea.document.edit(msg.version, [
          { from: msg.from, to: msg.to, insert: msg.insert },
        ]);
        if (snapshot) {
          snapshot.stale = true;
          renderToolbar();
        }
        send({ op: "refreshUi" });
      }
    } else if (msg.op === "stale") {
      if (myPomPath && msg.pomPath && !myPomPath.endsWith(msg.pomPath) && msg.pomPath !== myPomPath) {
        return;
      }
      if (snapshot) {
        snapshot.stale = Boolean(msg.stale);
        renderToolbar();
      }
    } else if (msg.op === "restore") {
      if (msg.tabId && msg.tabId !== tabId) return;
      const st = msg.state;
      if (st?.version === 1) {
        if (typeof st.selectedLeftId === "string" || st.selectedLeftId === null) {
          selectedLeftId = st.selectedLeftId;
        }
        if (typeof st.selectedRightId === "string" || st.selectedRightId === null) {
          selectedRightId = st.selectedRightId;
        }
        if (Array.isArray(st.leftExpanded)) {
          leftExpanded = new Set(st.leftExpanded.filter((id) => typeof id === "string"));
        }
        if (snapshot) {
          renderLeftTree();
          renderRightTree();
          if (typeof st.selectedKey === "string" && st.selectedKey && snapshot.selectedKey !== st.selectedKey) {
            send({ op: "selectKey", selectedKey: st.selectedKey });
          }
        }
      }
    }
  } catch {
    // ignore malformed host message
  }
});

async function bootstrap() {
  if (window.openidea?.tab) {
    els.btnOpenTab?.classList.add("hidden");
    try {
      const tabInfo = typeof window.openidea.tab.get === "function" ? await window.openidea.tab.get() : null;
      const rawParams = tabInfo?.params ?? window.openidea.tab.params;
      const parsed = typeof rawParams === "string" && rawParams ? JSON.parse(rawParams) : null;
      if (parsed?.pomPath) {
        myPomPath = String(parsed.pomPath);
      } else if (tabInfo?.key) {
        myPomPath = String(tabInfo.key);
      }
    } catch {
      // ignore invalid tab params
    }
  }
  let pomXmlText = "";
  let pomFileName = "";
  try {
    const doc = await window.openidea?.document?.get?.();
    if (doc?.text) pomXmlText = doc.text;
    if (doc?.name) pomFileName = String(doc.name);
    window.openidea?.document?.onChange?.(() => {
      if (snapshot) {
        snapshot.stale = true;
        renderToolbar();
      }
    });
  } catch {
    // non-document test harness fallback
  }
  send({ op: "ready", pomXmlText, pomFileName });
}

bootstrap();
