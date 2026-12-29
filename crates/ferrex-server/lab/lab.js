// Private session state deliberately lives only in this page's memory.
const $ = (id) => document.getElementById(id);
const state = { token: null, user: null, capabilities: null, recipes: [], snapshots: [], libraries: [], proposals: [], recipe: null, candidate: null, compare: [], edits: new Map(), previews: new Map(), poll: null, generation: 0 };
const API = '/api/v1';
const terminal = new Set(['succeeded', 'failed', 'cancelled']);
function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key.startsWith('on')) node.addEventListener(key.slice(2).toLowerCase(), value);
    else if (key === 'class') node.className = value;
    else if (key === 'text') node.textContent = value;
    else if (key in node && !key.startsWith('aria')) node[key] = value;
    else node.setAttribute(key, value);
  }
  for (const child of children.flat(Infinity)) if (child !== null && child !== undefined) node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  return node;
}
const muted = (text) => el('p', { class: 'muted' }, text);
const badge = (text, dim = false) => el('span', { class: `badge${dim ? ' dim' : ''}` }, text);
const actions = (...children) => el('div', { class: 'actions' }, children);
const button = (label, handler, cls = '', disabled = false) => el('button', { type: 'button', class: cls, disabled, onclick: (event) => perform(event.currentTarget, handler) }, label);
function field(label, input, help) { return el('label', { class: 'field' }, el('span', {}, label), input, help ? el('small', {}, help) : null); }
function input(value = '', type = 'text', attrs = {}) { return el('input', { type, value: value ?? '', ...attrs }); }
function select(options, value) { const node = el('select', {}, options.map(([v, label]) => el('option', { value: v }, label))); if (value != null) node.value = value; return node; }
function heading(kicker, title, subtitle, control) { return el('div', { class: 'page-heading' }, el('div', {}, el('p', { class: 'eyebrow' }, kicker), el('h1', {}, title), el('p', { class: 'subtitle' }, subtitle)), control); }
function panel(title, ...children) { return el('section', { class: 'panel' }, title ? el('h2', {}, title) : null, children); }
function empty(title, text) { return el('div', { class: 'empty' }, el('strong', {}, title), text); }
// The workbench can display two independent editors. Only reports owned by
// the current page or a mounted review contribute to the count.
const reports = new WeakMap();
const modal = $('feedback');
const failures = [];
let activeFailure = null;
let toastTimer;
const toasts = [];

function report(owner, title, messages) {
  reports.set(owner, [...new Set(messages.filter(Boolean))].map(message => ({ title, message })));
  if (owner.isConnected) updateIssues();
}

function updateIssues() {
  const issues = [...document.querySelectorAll('#view,.channel-review')].flatMap(node => reports.get(node) || []);
  $('issue-count').textContent = issues.length;
  $('issues').classList.toggle('attention', issues.length > 0);
  $('issues').setAttribute('aria-label', `Channel issues (${issues.length})`);
  if (modal.open && !activeFailure) {
    $('feedback-body').replaceChildren(...issues.map(issue =>
      el('section', {}, el('strong', {}, issue.title), el('p', {}, issue.message))));
    if (!issues.length) $('feedback-body').textContent = 'No current issues.';
  }
}

function present() {
  if (modal.open) return;
  activeFailure = failures.shift() || null;
  modal.setAttribute('role', activeFailure ? 'alertdialog' : 'dialog');
  $('feedback-title').textContent = activeFailure ? 'Action failed' : 'Channel issues';
  $('feedback-body').textContent = activeFailure?.message || '';
  modal.showModal();
  if (!activeFailure) updateIssues();
  $('feedback-body').scrollTop = 0;
  modal.querySelector('button').focus({ preventScroll: true });
}

function failed(message, control) {
  if (activeFailure?.message === message || failures.some(item => item.message === message)) return;
  const active = document.activeElement;
  const restore = !modal.open && active.matches('input,textarea,select,button,a[href]') ? active : control;
  failures.push({ message, restore });
  if (!modal.open) present();
}

$('issues').addEventListener('click', present);
modal.addEventListener('close', () => {
  const restore = activeFailure?.restore;
  activeFailure = null;
  if (restore?.isConnected && !restore.disabled) restore.focus({ preventScroll: true });
  if (failures.length) present();
});

function showToast() {
  clearTimeout(toastTimer);
  const host = $('toasts');
  host.replaceChildren();
  const next = toasts[0];
  if (!next) return;
  function dismiss() {
    if (toasts[0] !== next) return;
    toasts.shift();
    showToast();
  }
  const toast = el('div', { class: next.warning ? 'toast attention' : 'toast' },
    el('span', {}, next.message),
    el('button', { class: 'quiet', type: 'button', 'aria-label': 'Dismiss notification', onclick: dismiss }, '×'));
  const pause = () => clearTimeout(toastTimer);
  const resume = () => {
    if (toasts[0] !== next) return;
    pause();
    if (!toast.matches(':hover,:focus-within')) toastTimer = setTimeout(dismiss, next.warning ? 8000 : 4000);
  };
  toast.addEventListener('pointerenter', pause);
  toast.addEventListener('pointerleave', resume);
  toast.addEventListener('focusin', pause);
  toast.addEventListener('focusout', () => queueMicrotask(resume));
  host.append(toast);
  resume();
}

function notify(message, warning = false) {
  if (toasts.some(item => item.message === message)) return;
  toasts.push({ message, warning });
  if (toasts.length === 1) showToast();
}

function resetFeedback() {
  failures.length = toasts.length = 0;
  activeFailure = null;
  modal.close();
  $('feedback-body').replaceChildren();
  showToast();
}

async function perform(control, handler) {
  control.disabled = true;
  try { await handler(); }
  catch (error) { if (control.isConnected) failed(error.message, control); }
  finally { if (control.isConnected) control.disabled = false; }
}
async function api(path, method = 'GET', body) {
  const response = await fetch(API + path, { method, credentials: 'omit', cache: 'no-store', headers: { Accept: 'application/json', ...(body === undefined ? {} : { 'Content-Type': 'application/json' }), ...(state.token ? { Authorization: `Bearer ${state.token}` } : {}) }, ...(body === undefined ? {} : { body: JSON.stringify(body) }), signal: AbortSignal.timeout(30000) });
  const result = await response.json().catch(() => null);
  if (!response.ok || result?.status !== 'success') {
    if (response.status === 401 && state.token) { signOut(); notify('Your session expired. Sign in again to continue from saved work.', true); }
    const error = new Error((typeof result?.error === 'string' ? result.error : result?.error?.message) || result?.message || `Request failed (${response.status}).`); error.status = response.status; throw error;
  }
  return result.data;
}
function list(data) { return Array.isArray(data) ? data : data?.items || []; }
function signOut() {
  resetFeedback();
  stopPolling(); state.token = null; state.user = null; state.recipe = null; state.candidate = null;
  state.recipes = []; state.snapshots = []; state.proposals = []; state.compare = []; state.edits.clear(); state.previews.clear();
  $('account').replaceChildren(el('span', {}, 'Private authoring workspace')); render();
}
function stopPolling() {
  if (!state.poll) return;
  clearTimeout(state.poll.timer);
  state.poll.stopped = true;
  state.poll = null;
  for (const status of document.querySelectorAll('.run-card output')) status.textContent = 'Automatic updates paused';
}
function navigate(hash) { if (location.hash === hash) render(); else location.hash = hash; }
function signInView() {
  const username = input('', 'text', { required: true, autocomplete: 'username' });
  const password = input('', 'password', { required: true, autocomplete: 'current-password' });
  const submit = el('button', { type: 'submit', class: 'primary' }, 'Sign in');
  const form = el('form', { class: 'panel stack', onsubmit: async (event) => {
    event.preventDefault(); await perform(submit, async () => {
      const credentials = { username: username.value, password: password.value, device_name: 'Ferrex Channel Lab' }; password.value = '';
      const token = await api('/auth/login', 'POST', credentials); state.token = token.access_token;
      try { state.user = await api('/users/me'); } catch (error) { state.token = null; throw error; }
      $('account').replaceChildren(el('span', {}, state.user.display_name || state.user.username || 'Signed in'), button('Sign out', signOut, 'quiet'));
      resetFeedback(); await render();
    });
  } }, field('Username', username), field('Password', password), submit, muted('Use your Ferrex administrator account. Your session is kept only in this tab; reloading requires sign-in.'));
  return el('div', { class: 'signin' }, el('p', { class: 'eyebrow' }, 'A space to shape what’s next'), el('h1', {}, 'Build a channel worth watching.'), muted('Start with a library snapshot. Explore a grounded selection, refine it, and save a stopped channel for desktop.'), form);
}
async function loadIndex() {
  const results = await Promise.all([api('/channel-recipes?limit=100'), api('/lab/snapshots?limit=100'), api('/channel-proposals?limit=100'), api('/lab/capabilities').catch(error => { if (error.status === 404) return null; throw error; })]);
  [state.recipes, state.snapshots, state.proposals] = results.slice(0, 3).map(list); state.capabilities = results[3];
  state.libraries = list(await api('/libraries'));
}
const reviewTimers = new Set();
async function render() {
  for (const timer of reviewTimers) clearTimeout(timer);
  reviewTimers.clear();
  stopPolling(); const generation = ++state.generation;
  const route = location.hash.slice(1) || '/recipes';
  const page = route.startsWith('/compare') ? 'compare' : route === '/workbench' || route.startsWith('/recipes/') ? 'workbench' : 'recipes';
  for (const link of document.querySelectorAll('[data-nav]')) { const active = link.dataset.nav === page; link.classList.toggle('active', active); if (active) link.setAttribute('aria-current', 'page'); else link.removeAttribute('aria-current'); }
  reports.delete($('view'));
  if (!state.token) { $('view').replaceChildren(signInView()); updateIssues(); return; }
  $('view').replaceChildren(empty('Loading workspace', 'Reading saved authoring state…'));
  updateIssues();
  try {
    await loadIndex(); if (generation !== state.generation || !state.token) return;
    let view;
    if (page === 'recipes') view = recipesView();
    else if (page === 'workbench') {
      const id = route.split('/')[2] || state.recipe?.id;
      if (!id || id === 'new') view = newRecipeView();
      else { state.recipe = await api(`/channel-recipes/${encodeURIComponent(id)}`); if (state.candidate?.recipe_id !== id || state.candidate?.recipe_revision !== state.recipe.revision) state.candidate = null; view = workbenchView(); }
    } else {
      const ids = route.split('/').slice(2).filter(Boolean).slice(0, 2);
      if (ids.length) state.compare = await Promise.all(ids.map(id => api(`/channel-proposals/${encodeURIComponent(id)}`)));
      view = await compareView(generation);
    }
    if (generation !== state.generation || !state.token) return;
    $('view').replaceChildren(view);
    updateIssues();
  } catch (error) {
    if (generation !== state.generation || !state.token) return;
    $('view').replaceChildren(empty('Workspace unavailable', 'Your saved work is still on the server. Retry when the connection or service is ready.'), button('Retry', render));
    report($('view'), 'Workspace unavailable', [error.message]);
  }
}
function snapshotInfo(snapshot) {
  if (!snapshot) return muted('Select a prepared snapshot to inspect its coverage.');
  const rows = snapshot.rows || [], movies = rows.filter(row => row.media_id.Movie).length;
  return el('div', {}, el('div', { class: 'stats' }, ...[[movies, 'movies'], [rows.length - movies, 'series'], [rows.filter(row => row.available).length, 'available'], [rows.filter(row => row.synthetic_fields?.length).length, 'synthetic rows']].map(([n, label]) => el('div', { class: 'stat' }, el('strong', {}, n), el('span', {}, label)))), el('div', { class: 'snapshot-detail' }, `${rows.filter(row => row.summary).length}/${rows.length} with summaries · ${rows.filter(row => row.year != null).length}/${rows.length} with years\n${snapshot.captured_at_epoch_seconds ? `Captured ${new Date(snapshot.captured_at_epoch_seconds * 1000).toLocaleString()}.` : 'Capture time unavailable.'} Availability is frozen at capture; preview checks current availability.`), el('code', {}, `Snapshot ${snapshot.content_hash}`));
}
function recipesView() {
  const cards = state.recipes.map(recipe => el('article', { class: 'panel recipe-card' }, badge(`REVISION ${recipe.revision}`), el('h2', {}, recipe.title), muted(recipe.intent || 'No intent supplied.'), actions(button('Open recipe →', () => navigate(`#/recipes/${recipe.id}`), 'quiet'), button('Duplicate', async () => { const { snapshot_id, title, intent, filters, target_count, alternate_count, exact_movie_count, policy } = recipe; const copy = await api('/channel-recipes', 'POST', { snapshot_id, title: `${title} — copy`, intent, filters, target_count, alternate_count, exact_movie_count, policy }); navigate(`#/recipes/${copy.id}`); }, 'quiet'))));
  const recent = state.proposals.slice(0, 8).map(proposal => el('div', { class: 'history-row' }, el('div', {}, el('strong', {}, state.recipes.find(r => r.id === proposal.recipe_id)?.title || 'Proposal'), muted(`${modeLabel(proposal.mode)} · ${proposal.status}`)), button('Inspect', () => navigate(`#/compare/${proposal.id}`), 'quiet')));
  const capability = state.capabilities ? el('details', {}, el('summary', {}, 'Server capabilities'), el('pre', { class: 'muted capability-json' }, JSON.stringify(state.capabilities, null, 2))) : muted('Channel capabilities are unavailable on this server. Recipes and proposals remain usable; saving requires the shared channel API.');
  return el('div', {}, heading('01 / Recipes', 'A little intention. A better lineup.', 'Keep the recipe. Revisit the selection. Every proposal starts from an immutable library snapshot.', button('+ New recipe', () => navigate('#/recipes/new'), 'primary')), cards.length ? el('div', { class: 'grid three' }, cards) : panel(null, empty('Your first channel starts here', 'Choose a prepared snapshot and describe what you want to watch.'), button('Create a recipe', () => navigate('#/recipes/new'), 'primary')), el('div', { class: 'grid' }, panel('Recent proposals', recent.length ? recent : muted('Proposals appear after an explicit run in the workbench.')), panel('Prepared snapshots', ...state.snapshots.map(snapshot => el('div', { class: 'history-row' }, el('div', {}, el('strong', {}, snapshot.title), muted(`${snapshot.rows?.length ?? '—'} titles · ${snapshot.library_id}`)))), snapshotCapture(), capability)));
}
function snapshotCapture() {
  const library = select([['', 'Choose a library'], ...state.libraries.map(item => [item.id, item.name])]);
  library.required = true;
  const title = input('', 'text', { required: true, maxlength: 160, placeholder: 'Sunday library checkpoint' });
  const submit = el('button', { type: 'submit', class: 'quiet' }, 'Capture library snapshot');
  return el('details', {}, el('summary', {}, 'Prepare a snapshot from your library'), muted('Capture canonical metadata from one authorized library now. Later candidates read only this immutable snapshot. Capturing does not run inference or start playback.'), el('form', { class: 'stack', onsubmit: async event => {
    event.preventDefault(); await perform(submit, async () => { await api('/lab/snapshots', 'POST', { library_id: library.value, title: title.value.trim() }); notify('Library snapshot captured.'); await render(); });
  } }, field('Library', library), field('Snapshot title', title), submit));
}
function newRecipeView() { return el('div', {}, heading('02 / Workbench', 'Give your channel a direction.', 'Choose the frozen source and hard constraints. Intent guides selection; it never relaxes your filters.'), panel('New recipe', recipeForm(null)), state.snapshots.length ? null : panel('No prepared snapshots yet', muted('Capture an authorized library snapshot from Recipes before creating a recipe.'), button('Go to recipes', () => navigate('#/recipes')))); }
function recipeForm(recipe) {
  const snapshot = select([['', 'Choose a snapshot'], ...state.snapshots.map(s => [s.id, s.title])], recipe?.snapshot_id);
  snapshot.required = true;
  const info = el('div', {}, snapshotInfo(state.snapshots.find(s => s.id === snapshot.value)));
  snapshot.addEventListener('change', () => info.replaceChildren(snapshotInfo(state.snapshots.find(s => s.id === snapshot.value))));
  const title = input(recipe?.title || '', 'text', { required: true, maxlength: 160, placeholder: 'A slow Sunday afternoon' });
  const intent = el('textarea', { value: recipe?.intent || '', maxlength: 4000, placeholder: 'Quiet stories with a sense of place. A little mystery, nothing too bleak.' });
  const filters = recipe?.filters || {};
  const movies = input('', 'checkbox', { checked: !recipe || filters.media_kinds.includes('movie') });
  const series = input('', 'checkbox', { checked: !recipe || filters.media_kinds.includes('series') });
  const available = input('', 'checkbox', { checked: filters.available_only ?? true });
  const genres = input((filters.genres_any || []).join(', '));
  const minYear = input(filters.min_year, 'number', { min: 1800, max: 2200 });
  const maxYear = input(filters.max_year, 'number', { min: 1800, max: 2200 });
  const runtime = input(filters.max_runtime_minutes, 'number', { min: 1 });
  const target = input(recipe?.target_count ?? 8, 'number', { required: true, min: 1, max: 48 });
  const alternates = input(recipe?.alternate_count ?? 2, 'number', { required: true, min: 0, max: 8 });
  const exact = input(recipe?.exact_movie_count, 'number', { min: 0, max: 48, placeholder: 'Any mix' });
  const limit = input(recipe?.policy?.max_entries ?? 50, 'number', { required: true, min: 1, max: 50 });
  const excluded = [...(filters.exclude_media_ids || [])];
  const excludedView = el('div');
  function drawExclusions() {
    excludedView.replaceChildren(...excluded.map((id, index) => {
      const row = state.snapshots.flatMap(snapshot => snapshot.rows || []).find(row => JSON.stringify(row.media_id) === JSON.stringify(id));
      return el('div', { class: 'history-row' }, el('span', {}, row?.title || Object.values(id)[0]), button('Remove exclusion', () => { excluded.splice(index, 1); drawExclusions(); }, 'quiet'));
    }));
  }
  drawExclusions();
  const submit = el('button', { type: 'submit', class: 'primary' }, recipe ? 'Save recipe revision' : 'Create recipe');
  const form = el('form', { class: 'stack', onsubmit: async event => {
    event.preventDefault(); await perform(submit, async () => {
      const num = control => control.value === '' ? null : Number(control.value);
      if (!movies.checked && !series.checked) throw new Error('Select at least one media kind.');
      if (Number(target.value) + Number(alternates.value) > 48) throw new Error('Primary and alternate selections must total at most 48.');
      if (num(minYear) != null && num(maxYear) != null && num(minYear) > num(maxYear)) throw new Error('The year range ends before it starts.');
      if (num(exact) != null && num(exact) > Number(target.value)) throw new Error('Exact movie count cannot exceed the primary selection count.');
      const payload = { snapshot_id: snapshot.value, title: title.value.trim(), intent: intent.value.trim(), filters: { media_kinds: [movies.checked && 'movie', series.checked && 'series'].filter(Boolean), genres_any: genres.value.split(',').map(x => x.trim()).filter(Boolean), min_year: num(minYear), max_year: num(maxYear), max_runtime_minutes: num(runtime), exclude_media_ids: excluded, available_only: available.checked }, target_count: Number(target.value), alternate_count: Number(alternates.value), exact_movie_count: num(exact), policy: { max_entries: Number(limit.value), repeat: 'stop' } };
      const saved = recipe ? await api(`/channel-recipes/${recipe.id}`, 'PUT', { expected_revision: recipe.revision, recipe: payload }) : await api('/channel-recipes', 'POST', payload);
      state.recipe = saved; state.candidate = null; notify('Recipe saved. Build a new candidate checkpoint for this revision.'); navigate(`#/recipes/${saved.id}`);
    });
  } }, field('Recipe title', title), field('Selection intent', intent), field('Immutable source snapshot', snapshot), info,
    el('div', { class: 'divider' }), el('h3', {}, 'Hard constraints'), actions(el('label', { class: 'check' }, movies, 'Movies'), el('label', { class: 'check' }, series, 'Series'), el('label', { class: 'check' }, available, 'Available only')),
    field('Any of these genres', genres, 'Comma-separated; blank accepts all genres.'), el('div', { class: 'field-row' }, field('From year', minYear), field('Through year', maxYear)), field('Maximum runtime (minutes)', runtime, 'Missing runtime cannot satisfy a runtime limit.'),
    el('div', { class: 'field-row' }, field('Primary titles', target), field('Alternates', alternates), field('Exact movies', exact)), field('Maximum concrete channel entries', limit, 'Series expand through the shared channel service. Repeat policy: stop.'),
    excludedView, submit);
  return form;
}
function modeLabel(mode) { return ({ deterministic: 'Deterministic baseline', model_choice: 'Model choice', manual: 'Manual refinement' })[mode] || mode; }
function mediaDetails(media) { const kind = media.media_id.Movie ? 'Movie' : 'Series'; return [kind, media.year || 'Year unknown', media.runtime_minutes ? `${media.runtime_minutes} min` : 'Runtime unknown', ...(media.genres || [])].join(' · '); }
function mediaRow(row, index, controls) {
  const media = row.media;
  return el('article', { class: 'media-row' }, el('span', { class: 'media-number' }, String(index + 1).padStart(2, '0')), el('div', { class: 'media-body' }, el('h3', {}, media.title), el('p', {}, mediaDetails(media)), media.summary ? el('p', {}, media.summary) : el('p', {}, 'No summary in snapshot.'), row.reason ? el('p', {}, row.reason) : null, actions(badge(media.available ? 'Available at capture' : 'Metadata only', !media.available), media.synthetic_fields?.length ? badge(`Synthetic: ${media.synthetic_fields.join(', ')}`, true) : null), controls));
}
function workbenchView() {
  const recipe = state.recipe;
  const candidatePane = el('div');
  function drawCandidates() {
    const checkpoint = state.candidate;
    candidatePane.replaceChildren(panel(null, el('div', { class: 'panel-heading' }, el('h2', {}, 'Candidate checkpoint'), checkpoint ? badge('IMMUTABLE') : badge('NOT BUILT', true)), checkpoint ? el('div', {}, el('div', { class: 'stats' }, ...[[checkpoint.rows.length + checkpoint.exclusions.filter(row => row.reason === 'outside this bounded retrieval').length, 'eligible'], [checkpoint.rows.length, 'retrieved'], [checkpoint.exclusions.filter(row => row.reason === 'outside this bounded retrieval').length, 'not retrieved'], [checkpoint.exclusions.filter(row => row.reason !== 'outside this bounded retrieval').length, 'filtered out']].map(([n, label]) => el('div', { class: 'stat' }, el('strong', {}, n), el('span', {}, label)))), muted('Only these checkpoint references are eligible for selection. Excluded rows remain visible below.'), el('div', { class: 'media-list' }, checkpoint.rows.map((row, i) => mediaRow(row, i, button('Exclude from recipe', async () => {
      const { snapshot_id, title, intent, filters, target_count, alternate_count, exact_movie_count, policy } = recipe;
      await api(`/channel-recipes/${recipe.id}`, 'PUT', { expected_revision: recipe.revision, recipe: { snapshot_id, title, intent, filters: { ...filters, exclude_media_ids: [...filters.exclude_media_ids, row.media.media_id] }, target_count, alternate_count, exact_movie_count, policy } }); state.candidate = null; notify('Exclusion saved in a new recipe revision. Build candidates again.'); await render();
    }, 'quiet')))), el('details', {}, el('summary', {}, `${checkpoint.exclusions.length} excluded rows`), ...checkpoint.exclusions.map(exclusion => muted(`${Object.values(exclusion.media_id)[0]} — ${exclusion.reason}`))), el('details', {}, el('summary', {}, 'Checkpoint provenance'), el('code', {}, `Snapshot ${checkpoint.snapshot_hash}\nCandidates ${checkpoint.content_hash}`)), el('div', { class: 'divider' }), actions(button('Run baseline', () => createProposal('deterministic'), 'primary'), button('Run model choice', () => createProposal('model_choice'), '', state.capabilities?.model_choice === false)), muted(state.capabilities?.model_choice === false ? 'Model choice is not configured on this server. The deterministic baseline remains available.' : 'Baseline uses stable server selection. Model choice explicitly requests inference; the model may choose and order grounded references.')) : empty('Candidates come first', 'Build a frozen checkpoint from the saved recipe before running a proposal.'), button(checkpoint ? 'Rebuild candidates' : 'Build candidates', async () => { state.candidate = await api('/lab/candidates', 'POST', { recipe_id: recipe.id }); drawCandidates(); notify('Candidate checkpoint built from the saved recipe revision.'); }, checkpoint ? 'quiet' : 'primary')));
  }
  async function createProposal(mode) { const proposal = await api('/channel-proposals', 'POST', { recipe_id: recipe.id, candidate_id: state.candidate.id, mode, locked_refs: [], excluded_refs: [] }); state.compare = [proposal]; navigate(`#/compare/${proposal.id}`); }
  drawCandidates();
  const history = state.proposals.filter(p => p.recipe_id === recipe.id);
  return el('div', {}, heading('02 / Workbench', recipe.title, `Revision ${recipe.revision} · Edit constraints, inspect candidates, then run an explicit proposal.`, button('All recipes', () => navigate('#/recipes'), 'quiet')), el('div', { class: 'workbench' }, panel('Recipe & constraints', recipeForm(recipe)), el('div', {}, candidatePane, panel('Proposal history', history.length ? history.map(proposal => el('div', { class: 'history-row' }, el('div', {}, modeLabel(proposal.mode), muted(`${proposal.status} · recipe revision ${proposal.recipe_revision}`)), button('Compare', () => navigate(`#/compare/${proposal.id}`), 'quiet'))) : muted('No proposals yet.')))));
}
function editFor(proposal) {
  if (!state.edits.has(proposal.id)) state.edits.set(proposal.id, { items: proposal.items.map(item => item.reference), locked: new Set(proposal.locked_refs), excluded: new Set(proposal.excluded_refs), dirty: false });
  return state.edits.get(proposal.id);
}
async function compareView(generation) {
  const proposals = state.compare;
  if (!proposals.length) return el('div', {}, heading('03 / Compare & refine', 'Let the selection earn its place.', 'Open a proposal from Recipes or run one in the workbench.'), panel(null, empty('No proposal selected', 'A baseline and a model proposal can be compared on the same frozen candidates.'), button('Browse recipes', () => navigate('#/recipes'), 'primary')));
  let active = proposals[0];
  const recipe = state.recipes.find(recipe => recipe.id === active.recipe_id) || await api(`/channel-recipes/${active.recipe_id}`);
  const checkpoint = await api(`/lab/candidates/${active.candidate_id}`);
  const freshProposals = state.proposals.map(p => proposals.find(current => current.id === p.id) || p);
  const others = freshProposals.filter(p => p.id !== active.id && p.candidate_id === active.candidate_id);
  const comparison = select([['', 'Choose another proposal'], ...others.map(p => [p.id, `${modeLabel(p.mode)} · ${p.status} · ${p.id.slice(-8)}`])], proposals[1]?.id);
  comparison.addEventListener('change', () => navigate(`#/compare/${active.id}${comparison.value ? `/${comparison.value}` : ''}`));
  const runOther = mode => async () => { const proposal = await api(`/channel-proposals/${active.id}/fork`, 'POST', { expected_parent_hash: active.selection_hash, mode, locked_refs: active.locked_refs, excluded_refs: active.excluded_refs, items: null }); navigate(`#/compare/${active.id}/${proposal.id}`); };
  const baseline = button('New baseline', runOther('deterministic'), 'quiet', active.status !== 'succeeded');
  const model = button('New model choice', runOther('model_choice'), 'quiet', active.status !== 'succeeded' || state.capabilities?.model_choice === false);
  const controls = panel(null, el('div', { class: 'field-row' }, field('Compare the same candidate checkpoint', comparison), actions(baseline, model)));
  const check = () => startPolling(update, true);
  const build = proposal => proposalPanel(proposal, checkpoint, recipe, check);
  const grid = el('div', { class: proposals.length > 1 ? 'compare-grid' : '' }, proposals.map(build));
  const changes = el('div');
  const content = el('div', {}, heading('03 / Compare & refine', recipe.title, 'Check the selection, adjust the order or make a channel. Saving a refinement keeps the original proposal.', button('Back to workbench', () => navigate(`#/recipes/${recipe.id}`), 'quiet')), controls, grid, changes);
  // A completed run must not replace the other proposal's form, selection
  // or in-flight preview while somebody is writing a note.
  function update(updated, count) {
    updated.forEach((proposal, index) => {
      if (terminal.has(state.compare[index].status)) return;
      const previous = grid.children[index];
      if (terminal.has(proposal.status)) {
        const reading = previous.contains(document.activeElement);
        const next = build(proposal);
        previous.replaceWith(next);
        if (reading) {
          next.tabIndex = -1;
          next.focus({ preventScroll: true });
        }
      } else {
        previous.querySelector('.badge').textContent = proposal.status.toUpperCase();
        previous.querySelector('output').textContent = `Checked ${count} of 60 times`;
      }
      const option = [...comparison.options].find(option => option.value === proposal.id);
      if (option) option.textContent = `${modeLabel(proposal.mode)} · ${proposal.status} · ${proposal.id.slice(-8)}`;
    });
    if (active.status !== 'succeeded' && updated[0].status === 'succeeded') {
      active = updated[0];
      baseline.disabled = false;
      model.disabled = state.capabilities?.model_choice === false;
    }
    state.compare = updated;
    differences(updated);
    report($('view'), '', []);
  }
  function differences(proposals) {
    if (proposals.length !== 2 || !proposals.every(p => p.status === 'succeeded')) return;
    const [left, right] = proposals.map(p => p.items.map(item => item.reference));
    const kept = right.filter(ref => left.includes(ref));
    const added = proposals[1].items.filter(item => !left.includes(item.reference));
    const removed = proposals[0].items.filter(item => !right.includes(item.reference));
    const moved = kept.filter(ref => left.indexOf(ref) !== right.indexOf(ref));
    changes.replaceChildren(panel('Selection changes', muted('Right proposal compared with the left, using the same frozen candidates.'), actions(badge(`${kept.length} kept`), badge(`${added.length} added`), badge(`${removed.length} removed`), badge(`${moved.length} changed position`)), added.length ? muted(`Added: ${added.map(item => item.media.title).join(', ')}`) : null, removed.length ? muted(`Removed: ${removed.map(item => item.media.title).join(', ')}`) : null));
  }
  differences(proposals);
  const feedback = await Promise.all(proposals.map(p => api(`/channel-feedback?proposal_id=${encodeURIComponent(p.id)}&limit=100`)));
  const saved = feedback.flatMap(list);
  if (saved.length) content.append(panel('Recorded feedback', el('div', { class: 'feedback-list' }, ...saved.map(item => el('p', {}, `${item.request.preference || 'Unranked'} · relevance ${item.request.relevance ?? '—'}/5 · cohesion ${item.request.cohesion ?? '—'}/5 · ${item.request.note || 'No note'}`)))));
  if (generation === state.generation && state.token) startPolling(update);
  return content;
}
function proposalPanel(proposal, checkpoint, recipe, check) {
  const box = panel(null);
  box.classList.add('proposal');
  const title = el('div', { class: 'panel-heading' }, el('h2', {}, modeLabel(proposal.mode)), badge(proposal.status.toUpperCase(), proposal.status !== 'succeeded'));
  box.append(title, muted(`Proposal ${proposal.id.slice(-8)} · recipe revision ${proposal.recipe_revision}`));
  if (proposal.parent_id) box.append(muted(`Forked from ${proposal.parent_id.slice(-8)}. Candidate checkpoint reused; no new retrieval.`));
  if (!terminal.has(proposal.status)) {
    const progress = el('output', { class: 'inline-note' }, 'Checking every two seconds');
    box.append(el('div', { class: 'run-card' }, 'Updates stop after two minutes. Check again without starting another run.', progress),
      actions(button('Check now', check, 'quiet'), button('Stop updates', () => {
        stopPolling();
        notify('Automatic updates stopped. The proposal may still be running on the server.');
      }, 'quiet'), button('Cancel proposal', async () => {
        await api(`/channel-proposals/${proposal.id}/cancel`, 'POST', {});
        if (box.isConnected) await check();
      }, 'danger')));
    return box;
  }
  if (proposal.status !== 'succeeded') { box.append(empty(proposal.status === 'failed' ? 'Proposal failed' : 'Proposal cancelled', proposal.error || 'No accepted selection was produced. Saved channels were not changed.')); return box; }
  const draft = editFor(proposal);
  const rows = el('div', { class: 'media-list' });
  const draftNotice = el('p', { class: 'inline-note' });
  const channel = channelReview(proposal, checkpoint, recipe, draft);
  box.append(button('Make a channel', channel.focus, 'channel-jump'));
  function changed(index, focus) {
    draft.dirty = true;
    channel.changed();
    drawRows();
    // Rebuilding a row removes the active element. Keep keyboard users
    // with the title they moved, even at either end of the order.
    const row = rows.children[index];
    const target = row.querySelector(focus);
    if (target && !target.disabled) target.focus();
    else {
      row.tabIndex = -1;
      row.focus();
    }
  }
  function drawRows() {
    draftNotice.textContent = draft.dirty ? 'Save a refined proposal to review your new order, or reset your edits.' : 'Lock titles to keep them in the lineup. Use the arrows to change the order.';
    rows.replaceChildren(...draft.items.map((reference, index) => {
      const candidate = checkpoint.rows.find(row => row.reference === reference);
      if (!candidate) return muted(`Missing checkpoint reference ${reference}; saving will be rejected.`);
      const selected = proposal.items.find(item => item.reference === reference) || candidate;
      const replacement = select([['', 'Replace with…'], ...checkpoint.rows.filter(row => !draft.items.includes(row.reference) && !draft.excluded.has(row.reference)).map(row => [row.reference, row.media.title])]);
      replacement.setAttribute('aria-label', `Replace ${candidate.media.title}`);
      replacement.addEventListener('change', () => { if (!replacement.value) return; draft.excluded.add(reference); draft.items[index] = replacement.value; changed(index, 'select'); });
      const inheritedLock = proposal.locked_refs.includes(reference);
      const lock = button(inheritedLock ? 'Required' : draft.locked.has(reference) ? 'Unlock' : 'Lock', () => { draft.locked.has(reference) ? draft.locked.delete(reference) : draft.locked.add(reference); changed(index, '[aria-pressed]'); }, 'quiet', inheritedLock);
      lock.setAttribute('aria-pressed', String(draft.locked.has(reference)));
      lock.setAttribute('aria-label', lock.textContent + ' ' + candidate.media.title);
      const up = button('↑', () => { [draft.items[index - 1], draft.items[index]] = [draft.items[index], draft.items[index - 1]]; changed(index - 1, '.move-up'); }, 'quiet', index === 0); up.setAttribute('aria-label', `Move ${candidate.media.title} earlier`);
      const down = button('↓', () => { [draft.items[index + 1], draft.items[index]] = [draft.items[index], draft.items[index + 1]]; changed(index + 1, '.move-down'); }, 'quiet', index === draft.items.length - 1); down.setAttribute('aria-label', `Move ${candidate.media.title} later`);
      up.classList.add('move-up');
      down.classList.add('move-down');
      const change = draft.locked.has(reference)
        ? el('span', { class: 'lock-note' }, inheritedLock ? 'An earlier proposal locked this title. You can still move it.' : 'Unlock to replace this title.')
        : replacement;
      const row = mediaRow(selected, index, el('div', { class: 'stack' }, actions(lock, up, down), change));
      row.classList.toggle('locked', draft.locked.has(reference));
      return row;
    }));
  }
  drawRows();
  async function fork(mode) {
    const result = await api(`/channel-proposals/${proposal.id}/fork`, 'POST', { expected_parent_hash: proposal.selection_hash, mode, locked_refs: [...draft.locked], excluded_refs: [...draft.excluded], items: mode === 'manual' ? draft.items : null });
    state.edits.delete(proposal.id);
    if (!state.previews.get(proposal.id)?.sent) state.previews.delete(proposal.id);
    navigate(`#/compare/${result.id}/${proposal.id}`);
  }
  box.append(rows, draftNotice, actions(button('Save refined proposal', () => fork('manual'), 'primary'), button('Rerun with locks', () => fork('model_choice'), 'quiet', state.capabilities?.model_choice === false), button('Reset edits', () => { state.edits.delete(proposal.id); render(); }, 'quiet')));
  if (proposal.alternates.length) box.append(el('details', {}, el('summary', {}, proposal.alternates.length === 1 ? '1 alternate' : `${proposal.alternates.length} alternates`), proposal.alternates.map((row, index) => mediaRow(row, index))));
  box.append(el('details', {}, el('summary', {}, 'Grounding & provenance'), muted(`Candidate checkpoint ${proposal.candidate_id}`), el('code', {}, `Selection ${proposal.selection_hash}`), muted('Titles and factual summaries come from the immutable snapshot. Feedback is personal judgement.')));
  box.append(channel.area, el('div', { class: 'divider' }), feedbackForm(proposal));
  return box;
}
function feedbackForm(proposal) {
  const score = () => select([['', 'Not rated'], ...[1, 2, 3, 4, 5].map(n => [String(n), `${n} / 5`])]);
  const relevance = score(), cohesion = score();
  const preference = select([['', 'No preference recorded'], ['preferred', 'Prefer this selection'], ['tie', 'Tie'], ['neither', 'Neither']]);
  const wouldSave = select([['', 'Undecided'], ['yes', 'Would save / watch'], ['no', 'Would not save']]);
  const note = el('textarea', { rows: 2, placeholder: 'What fits? What feels out of place?', maxlength: 4000 });
  const submit = el('button', { type: 'submit', class: 'quiet' }, 'Record feedback');
  return el('form', { class: 'stack', onsubmit: async event => { event.preventDefault(); await perform(submit, async () => {
    const draft = editFor(proposal);
    const ratedRefs = new Set([...proposal.items, ...proposal.alternates].map(item => item.reference));
    await api('/channel-feedback', 'POST', { proposal_id: proposal.id, compared_proposal_id: state.compare.find(p => p.id !== proposal.id)?.id || null, relevance: relevance.value ? Number(relevance.value) : null, cohesion: cohesion.value ? Number(cohesion.value) : null, preference: preference.value || null, would_save: wouldSave.value ? wouldSave.value === 'yes' : null, keep_refs: [...draft.locked].filter(ref => ratedRefs.has(ref)), remove_refs: [...draft.excluded].filter(ref => ratedRefs.has(ref)), note: note.value }); notify('Feedback recorded against the original proposal; your refinement remains in this tab.');
  }); } }, el('h3', {}, 'Your judgement'), el('div', { class: 'field-row' }, field('Relevance', relevance), field('Cohesion', cohesion)), field('Compared preference', preference), field('Worth watching?', wouldSave), field('Personal note', note), submit);
}
async function previewChannel(proposal, title, snapshot) {
  try { return await api('/channels/preview', 'POST', { title, library_id: snapshot.library_id, source: { kind: 'proposal', proposal_id: proposal.id }, policy: proposal.policy }); }
  catch (error) { if (error.status === 404) throw new Error('The server could not preview this lineup. Your proposal is still saved.'); throw error; }
}
async function saveChannel(preview, command) {
  return api('/channels', 'POST', { preview_id: preview.preview_id, command_id: command });
}
// Match semantic objects independently of JSON object-key serialization order.
// Array order, typed media identity, resume offsets, locks and policy stay significant.
function canonicalJSON(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJSON).join(',')}]`;
  if (value && typeof value === 'object') return `{${Object.keys(value).sort().map(key => `${JSON.stringify(key)}:${canonicalJSON(value[key])}`).join(',')}}`;
  return JSON.stringify(value);
}
async function expectedLineupHash(preview) {
  const entries = preview.entries.map(({ media_id, title, duration_ms, resume_position_ms, source_media_id, locked }) => ({ media_id, title, duration_ms, resume_position_ms, source_media_id, locked }));
  const bytes = new TextEncoder().encode(canonicalJSON({ lineup_schema_version: preview.schema_version, entries }));
  const digest = await crypto.subtle.digest('SHA-256', bytes);
  return `sha256:${Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')}`;
}
function verifyDefinition(definition, expected, channelId) {
  if (!definition?.id || (channelId && definition.id !== channelId)) throw new Error('The returned channel identity does not match the saved channel.');
  if (definition.archived || definition.schema_version !== expected.schema_version) throw new Error('The saved channel schema or archived state differs from the accepted preview.');
  const actual = definition.preview;
  if (!expected.content_hash || actual?.preview_id !== expected.preview_id || actual.content_hash !== expected.content_hash) throw new Error('The saved definition does not match the accepted preview identity and content hash.');
  if (actual.schema_version !== expected.schema_version || canonicalJSON(actual.request) !== canonicalJSON(expected.request) || canonicalJSON(actual.entries) !== canonicalJSON(expected.entries) || canonicalJSON(actual.authoring_provenance) !== canonicalJSON(expected.authoring_provenance)) throw new Error('The saved definition changed the preview policy, source, ordered entries, locks, or resume offsets.');
}
async function verifySavedChannel(record) {
  const saved = record.savedDefinition;
  verifyDefinition(saved, record.preview);
  const [definition, session] = await Promise.all([
    api(`/channels/${encodeURIComponent(saved.id)}`),
    api(`/channels/${encodeURIComponent(saved.id)}/session`),
  ]);
  verifyDefinition(definition, record.preview, saved.id);
  if (definition.revision !== saved.revision) throw new Error('The channel revision changed before readback completed. Check the channel in Ferrex.');
  if (session.channel_id !== saved.id || session.lineup?.definition_revision !== saved.revision || session.lineup.content_hash !== await expectedLineupHash(record.preview) || canonicalJSON(session.lineup.entries) !== canonicalJSON(record.preview.entries)) throw new Error('The saved lineup differs from the accepted preview hash or ordered entries. Inspect the channel before starting it.');
  if (session.status !== 'paused' || session.ticket !== null) throw new Error('The channel is no longer stopped. Another client may have started it before readback completed.');
  return definition;
}
// Lab supplies a proposal identity. The server chooses concrete occurrences,
// including the episodes contributed by each accepted series.
function checkChannelPreview(preview, proposal, title, library) {
  const expected = {
    title, library_id: library, additional_library_ids: [],
    source: { kind: 'proposal', proposal_id: proposal.id },
    policy: { max_entries: 50, repeat: 'stop', ...proposal.policy },
  };
  const provenance = preview?.authoring_provenance;
  const rows = preview?.entries;
  if (!preview?.preview_id || !preview.content_hash || preview.schema_version !== 1 ||
      !Number.isSafeInteger(preview.expires_at) || preview.expires_at <= 0 || preview.collection_source ||
      canonicalJSON(preview.request) !== canonicalJSON(expected) ||
      !provenance || provenance.proposal_id !== proposal.id || provenance.library_id !== library ||
      !['recipe_id', 'recipe_revision', 'snapshot_hash', 'candidate_hash', 'selection_hash']
        .every(key => provenance[key] === proposal[key]) ||
      canonicalJSON(provenance.policy) !== canonicalJSON(proposal.policy) ||
      !Array.isArray(rows) || rows.length > expected.policy.max_entries) {
    throw new Error('This preview doesn’t match the proposal. Reopen the proposal and review it again.');
  }
  const selected = proposal.items.map(item => item.media.media_id);
  const locked = proposal.items.filter(item => proposal.locked_refs.includes(item.reference)).map(item => item.media.media_id);
  const required = new Set(locked.map(canonicalJSON));
  const sources = new Set(selected.map(canonicalJSON));
  const present = new Set();
  const occurrences = new Set();
  if (canonicalJSON(selected) !== canonicalJSON(provenance.media_ids) ||
      canonicalJSON(locked) !== canonicalJSON(provenance.locked_media_ids)) {
    throw new Error('The preview uses a different selection. Reopen the proposal to check the titles.');
  }
  for (const row of rows) {
    const source = canonicalJSON(row.source_media_id);
    const matches = row.source_media_id?.Series
      ? Boolean(row.media_id?.Episode) : row.media_id?.Movie && source === canonicalJSON(row.media_id);
    if (!matches || !row.occurrence_id || occurrences.has(row.occurrence_id) || !sources.has(source) ||
        row.locked !== required.has(source) || typeof row.title !== 'string' ||
        !Number.isSafeInteger(row.resume_position_ms) || row.resume_position_ms < 0 ||
        (row.duration_ms != null && (!Number.isSafeInteger(row.duration_ms) || row.duration_ms < 0))) {
      throw new Error('A title or its required status changed. Review the selection again.');
    }
    occurrences.add(row.occurrence_id);
    present.add(source);
  }
  if (locked.some(id => !present.has(canonicalJSON(id)))) {
    throw new Error('A required selection is missing. Check the selection and title limit.');
  }
}

function channelTime(ms) {
  const seconds = Math.floor(ms / 1000);
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor(seconds / 60) % 60;
  const pad = n => String(n).padStart(2, '0');
  return `${hours ? hours + ':' + pad(minutes) : minutes}:${pad(seconds % 60)}`;
}

function reviewOrder(proposal, preview) {
  const entries = preview.entries;
  const required = entries.filter(row => row.locked).length;
  const count = entries.length === 1 ? '1 title' : `${entries.length} titles`;
  const summary = [count, required ? `${required} required` : null];
  if (entries.length && entries.every(row => row.duration_ms > 0)) {
    const remaining = entries.reduce((sum, row) => sum + Math.max(0, row.duration_ms - row.resume_position_ms), 0);
    if (remaining > 0) summary.push(`${channelTime(remaining)} remaining`);
  }
  const names = new Map(proposal.items.map(item => [canonicalJSON(item.media.media_id), item.media.title]));
  const order = el('ol', { class: 'channel-order', role: 'list', 'aria-label': 'Play order' });
  const extended = entries.length > 4;
  for (const [index, row] of entries.entries()) {
    const series = row.source_media_id.Series && names.get(canonicalJSON(row.source_media_id));
    const details = [
      series || (row.media_id?.Movie ? 'Movie' : 'Episode'),
      row.duration_ms > 0 ? channelTime(row.duration_ms) : null,
      row.resume_position_ms > 0 ? `Resume at ${channelTime(row.resume_position_ms)}` : null,
    ];
    order.append(el('li', {},
      el('span', { class: 'channel-number', 'aria-hidden': 'true' }, index + 1),
      el('div', {}, el('strong', {}, row.title || 'Untitled'), muted(details.filter(Boolean).join(' · '))),
      row.locked ? el('span', { class: 'channel-required' }, 'Required') : null));
  }
  let more;
  if (extended) {
    const label = `Show all ${entries.length} titles`;
    order.classList.add('compact');
    more = el('button', { type: 'button', class: 'channel-more quiet', 'aria-expanded': 'false', onclick: () => {
      const compact = order.classList.toggle('compact');
      more.textContent = compact ? label : 'Show fewer titles';
      more.setAttribute('aria-expanded', String(!compact));
      if (compact) more.scrollIntoView({ block: 'nearest' });
      else {
        const firstNewTitle = order.children[4];
        firstNewTitle.tabIndex = -1;
        firstNewTitle.focus({ preventScroll: true });
        firstNewTitle.scrollIntoView({ block: 'nearest' });
      }
    } }, label);
  }
  return el('div', { class: 'channel-lineup' },
    el('h4', {}, preview.request.title), muted(summary.filter(Boolean).join(' · ')),
    required ? muted('Required titles can move but must stay in the lineup.') : null,
    entries.length ? order : empty('No playable titles', 'You can save this lineup and edit the channel before watching.'),
    more, el('details', {}, el('summary', {}, 'Preview details'), el('code', {}, preview.content_hash)));
}

// Only one save operation can own a review. Changing a draft retires a
// preview read, but never discards the receipt of a save already sent.
function channelReview(proposal, checkpoint, recipe, draft) {
  const area = el('section', { class: 'channel-review', tabIndex: -1, 'aria-label': 'Make a channel' });
  const id = proposal.id;
  const current = record => state.token && state.previews.get(id) === record;
  const visible = () => area.isConnected && state.edits.get(id) === draft;
  let expiry;
  let name = draft.channelName ?? state.previews.get(id)?.title ?? recipe.title;
  function show(...nodes) {
    const focused = area.contains(document.activeElement);
    area.removeAttribute('aria-busy');
    clearTimeout(expiry);
    reviewTimers.delete(expiry);
    area.replaceChildren(...nodes);
    if (focused) area.focus({ preventScroll: true });
  }
  function refreshIssues(record, expired = false) {
    const warnings = [];
    if (record?.error) warnings.push(record.error);
    if (record?.preview && !record.sent) {
      warnings.push(...(record.preview.warnings || []));
      if (!record.command) warnings.push('Preview only. To save and verify this lineup, open Channel Lab over HTTPS in a current browser.');
      else if (expired) warnings.push('Preview expired. Check the play order again before saving.');
    }
    report(area, record?.title || 'Channel lineup', warnings);
  }
  function loading(record, initiated = false) {
    const progress = el('p', { role: 'status' }, record.savedDefinition ? 'Checking the saved channel…' : record.sent ? 'Saving and checking the channel…' : 'Checking the play order…');
    if (initiated) {
      // Keep the form and its dimensions until a result can replace it.
      area.focus({ preventScroll: true });
      for (const child of area.children) child.inert = true;
      progress.className = 'channel-progress';
      area.setAttribute('aria-busy', 'true');
      area.append(progress);
    } else show(progress);
    record.pending.then(() => {
      if (!visible() || !current(record)) return;
      const reading = area.contains(document.activeElement);
      area.removeAttribute('aria-busy');
      progress.remove();
      for (const child of area.children) child.inert = false;
      // On a refused preview the name and its selection still belong to this form.
      if (record.error && !record.sent && area.querySelector('input')) refreshIssues(record);
      else draw();
      if (reading && !record.error) area.scrollIntoView({ block: 'start' });
      if (record.error) failed(record.error, area.querySelector('input,button') || area);
      else if (!record.sent && reports.get(area)?.length) notify('Check Channel issues before saving this lineup.', true);
    });
  }
  function request() {
    const previous = state.previews.get(id);
    if (!visible() || draft.dirty || previous?.sent || previous?.pending) return;
    const record = { title: name.trim() };
    state.previews.set(id, record);
    record.pending = (async () => {
      const snapshot = state.snapshots.find(item => item.id === checkpoint.snapshot_id) ||
        await api(`/lab/snapshots/${checkpoint.snapshot_id}`);
      if (!current(record)) return;
      const preview = await previewChannel(proposal, record.title, snapshot);
      if (!current(record)) return;
      checkChannelPreview(preview, proposal, record.title, snapshot.library_id);
      // A browser on a local network may allow a preview without exposing
      // the APIs needed to give a save its identity and verify the result.
      if (typeof globalThis.crypto?.randomUUID === 'function' &&
          typeof globalThis.crypto?.subtle?.digest === 'function') {
        record.command = crypto.randomUUID();
      }
      record.preview = preview;
    })().catch(error => { record.error = error.message; }).finally(() => { record.pending = null; });
    loading(record, true);
  }
  function save(record) {
    if (!visible() || !current(record) || !record.command || record.pending || record.verified) return;
    const firstSend = !record.sent;
    if (firstSend && (draft.dirty || Date.now() >= record.preview.expires_at * 1000)) return draw();
    record.sent = true;
    record.error = null;
    record.pending = (async () => {
      if (!record.savedDefinition) record.savedDefinition = await saveChannel(record.preview, record.command);
      if (current(record)) record.verified = await verifySavedChannel(record);
    })().catch(error => {
      if (firstSend && !record.savedDefinition && [400, 403, 404, 409, 422].includes(error.status)) {
        // A definitive refusal permits a fresh preview. Ambiguous replies
        // retain both identifiers, even after the preview expires.
        record.sent = false;
        record.preview = null;
      }
      record.error = error.message;
    }).finally(() => { record.pending = null; });
    loading(record, true);
  }
  function editName(record) {
    if (!visible() || !current(record) || record.pending || (record.sent && !record.verified)) return;
    state.previews.delete(id);
    draw();
    area.querySelector('input')?.focus();
  }
  function draw() {
    const record = state.previews.get(id);
    if (record?.pending) return loading(record);
    refreshIssues(record);
    if (record?.verified) {
      const saved = record.verified;
      const count = saved.preview.entries.length;
      return show(el('div', { class: 'saved', role: 'status' },
        el('h3', {}, 'Channel saved and verified'), el('strong', {}, saved.preview.request.title),
        muted(`${count === 1 ? '1 title' : count + ' titles'} · Saved without starting playback.`),
        el('p', {}, count ? 'Open Channels on your phone, TV or desktop and choose Play when you’re ready.'
          : 'Open Channels and edit this lineup to add playable titles.'),
        el('details', {}, el('summary', {}, 'Saved channel details'),
          el('code', {}, `Channel ${saved.id} · revision ${saved.revision}`), el('code', {}, saved.preview.content_hash))),
        button('Make another channel', () => editName(record), 'quiet'));
    }
    if (record?.sent) {
      const saved = record.savedDefinition;
      return show(el('div', { class: 'channel-recovery' },
        el('h3', {}, saved ? 'Check the saved channel' : 'Save not confirmed'),
        el('strong', {}, record.title),
        muted(saved ? 'Ferrex received the save. Retry verification to check the order without creating another channel.'
          : 'This channel may already exist. Retry the same save to avoid a duplicate.'),
        el('details', {}, el('summary', {}, 'What happened?'), muted(record.error),
          saved?.id ? el('code', {}, `Channel ${saved.id}`) : null)),
        button(saved ? 'Retry verification' : 'Retry save', () => save(record), 'primary'));
    }
    if (draft.dirty) return show(el('h3', {}, 'Make a channel'),
      muted('Save a refined proposal or reset your edits to review a lineup.'));
    if (proposal.candidate_id !== checkpoint.id || proposal.recipe_id !== recipe.id) {
      return show(button('Open this proposal to review it', () => navigate(`#/compare/${id}`)));
    }
    if (!record?.preview) {
      const fieldName = input(name, 'text', { required: true, autocomplete: 'off' });
      const review = el('button', { type: 'submit', class: 'primary' }, 'Review lineup');
      const hint = el('small', { role: 'status' });
      function validate() {
        name = fieldName.value;
        draft.channelName = name;
        const size = new TextEncoder().encode(name.trim()).length;
        hint.textContent = !size ? 'Enter a name to continue.' : size > 200 ? 'Choose a shorter name.' : '';
        review.disabled = !!hint.textContent;
      }
      fieldName.addEventListener('input', validate);
      validate();
      return show(el('h3', {}, 'Make a channel'),
        muted('Check which titles are available and how the series expand into episodes. You’ll review the order before saving.'),
        el('form', { onsubmit: event => { event.preventDefault(); validate(); if (!review.disabled) request(); } },
          field('Channel name', fieldName), hint, review));
    }
    const preview = record.preview;
    const time = new Date(preview.expires_at * 1000);
    const left = time.getTime() - Date.now();
    if (!record.command) {
      return show(el('h3', {}, 'Review lineup · Preview only'), reviewOrder(proposal, preview),
        actions(button('Refresh preview', request, 'quiet'), button('Edit name', () => editName(record), 'quiet')));
    }
    const saveButton = button('Save channel', () => save(record), 'primary');
    const refresh = button('Refresh preview', request, 'quiet');
    const until = el('time', { dateTime: time.toISOString() }, time.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }));
    const status = el('p', { class: 'channel-hint' }, 'Save to Channels without starting playback. Review by ', until);
    show(el('h3', {}, 'Review lineup'), reviewOrder(proposal, preview), status,
      actions(saveButton, button('Edit name', () => editName(record), 'quiet'), refresh));
    function expire() {
      if (state.previews.get(id) !== record || record.sent || record.pending) return;
      if (saveButton === document.activeElement) refresh.focus({ preventScroll: true });
      saveButton.disabled = true;
      refresh.className = 'primary';
      status.replaceChildren('Save to Channels without starting playback. Expired at ', until);
      refreshIssues(record, true);
      if (visible()) notify('This lineup preview expired. Refresh it to save.', true);
    }
    if (left <= 0) expire();
    else {
      expiry = setTimeout(expire, Math.min(left + 1, 2_147_483_647));
      reviewTimers.add(expiry);
    }
  }
  draw();
  return {
    area,
    focus() {
      area.scrollIntoView({ block: 'start' });
      (area.querySelector('input') || area).focus({ preventScroll: true });
    },
    changed() {
      if (!state.previews.get(id)?.sent) {
        state.previews.delete(id);
        draw();
      }
    },
  };
}

function startPolling(update, immediate = false) {
  stopPolling();
  if (!state.compare.some(proposal => !terminal.has(proposal.status))) return;
  const poll = { count: 0, stopped: false, timer: null, deadline: Date.now() + 120000 }; state.poll = poll;
  const tick = async (manual = false) => {
    if (poll.stopped || !state.token) return;
    try {
      const updated = await Promise.all(state.compare.map(proposal => terminal.has(proposal.status) ? proposal : api(`/channel-proposals/${proposal.id}`)));
      if (poll.stopped) return;
      update(updated, ++poll.count);
      if (updated.every(proposal => terminal.has(proposal.status))) {
        stopPolling();
        return;
      }
      if (poll.count >= 60 || Date.now() >= poll.deadline) {
        stopPolling();
        notify('Automatic updates paused after two minutes. Use Check now to read the latest server status.');
        return;
      }
      poll.timer = setTimeout(tick, 2000);
    } catch (error) {
      if (poll.stopped || !state.token) return;
      stopPolling();
      report($('view'), 'Automatic updates paused', [error.message]);
      if (manual) throw error;
      notify('Automatic updates paused. Use Check now to try again.', true);
    }
  };
  if (immediate) return tick(true);
  poll.timer = setTimeout(tick, 2000);
}
window.addEventListener('hashchange', render);
window.addEventListener('pagehide', stopPolling);
render();
