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
function notify(message, error = false) { $('notice').textContent = message; $('notice').className = `notice${error ? ' error' : ''}`; $('notice').hidden = false; }
function clearNotice() { $('notice').hidden = true; }
async function perform(control, handler) {
  control.disabled = true;
  try { await handler(); } catch (error) { notify(error.message, true); }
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
  stopPolling(); state.token = null; state.user = null; state.recipe = null; state.candidate = null;
  state.recipes = []; state.snapshots = []; state.proposals = []; state.compare = []; state.edits.clear(); state.previews.clear();
  $('account').replaceChildren(document.createTextNode('Private authoring workspace')); render();
}
function stopPolling() { if (state.poll) { clearTimeout(state.poll.timer); state.poll.stopped = true; state.poll = null; } }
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
      clearNotice(); await render();
    });
  } }, field('Username', username), field('Password', password), submit, muted('Use your Ferrex administrator account. Your session is kept only in this tab; reloading requires sign-in.'));
  return el('div', { class: 'signin' }, el('p', { class: 'eyebrow' }, 'A space to shape what’s next'), el('h1', {}, 'Build a channel worth watching.'), muted('Start with a library snapshot. Explore a grounded selection, refine it, and save a stopped channel for desktop.'), form);
}
async function loadIndex() {
  const results = await Promise.all([api('/channel-recipes?limit=100'), api('/lab/snapshots?limit=100'), api('/channel-proposals?limit=100'), api('/lab/capabilities').catch(error => { if (error.status === 404) return null; throw error; })]);
  [state.recipes, state.snapshots, state.proposals] = results.slice(0, 3).map(list); state.capabilities = results[3];
  state.libraries = list(await api('/libraries'));
}
async function render() {
  stopPolling(); const generation = ++state.generation;
  const route = location.hash.slice(1) || '/recipes';
  const page = route.startsWith('/compare') ? 'compare' : route === '/workbench' || route.startsWith('/recipes/') ? 'workbench' : 'recipes';
  for (const link of document.querySelectorAll('[data-nav]')) { const active = link.dataset.nav === page; link.classList.toggle('active', active); if (active) link.setAttribute('aria-current', 'page'); else link.removeAttribute('aria-current'); }
  if (!state.token) { $('view').replaceChildren(signInView()); return; }
  $('view').replaceChildren(empty('Loading workspace', 'Reading saved authoring state…'));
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
      view = await compareView();
    }
    if (generation !== state.generation || !state.token) return;
    $('view').replaceChildren(view);
    if (page === 'compare') startPolling();
  } catch (error) { if (generation === state.generation && state.token) { $('view').replaceChildren(empty('Workspace unavailable', 'Your saved work is still on the server. Retry when the connection or service is ready.'), button('Retry', render)); notify(error.message, true); } }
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
async function compareView() {
  const proposals = state.compare;
  if (!proposals.length) return el('div', {}, heading('03 / Compare & refine', 'Let the selection earn its place.', 'Open a proposal from Recipes or run one in the workbench.'), panel(null, empty('No proposal selected', 'A baseline and a model proposal can be compared on the same frozen candidates.'), button('Browse recipes', () => navigate('#/recipes'), 'primary')));
  const active = proposals[0];
  const recipe = state.recipes.find(recipe => recipe.id === active.recipe_id) || await api(`/channel-recipes/${active.recipe_id}`);
  const checkpoint = await api(`/lab/candidates/${active.candidate_id}`);
  const freshProposals = state.proposals.map(p => proposals.find(current => current.id === p.id) || p);
  const others = freshProposals.filter(p => p.id !== active.id && p.candidate_id === active.candidate_id);
  const comparison = select([['', 'Choose another proposal'], ...others.map(p => [p.id, `${modeLabel(p.mode)} · ${p.status} · ${p.id.slice(-8)}`])], proposals[1]?.id);
  comparison.addEventListener('change', () => navigate(`#/compare/${active.id}${comparison.value ? `/${comparison.value}` : ''}`));
  const runOther = mode => async () => { const proposal = await api(`/channel-proposals/${active.id}/fork`, 'POST', { expected_parent_hash: active.selection_hash, mode, locked_refs: active.locked_refs, excluded_refs: active.excluded_refs, items: null }); navigate(`#/compare/${active.id}/${proposal.id}`); };
  const controls = panel(null, el('div', { class: 'field-row' }, field('Compare the same candidate checkpoint', comparison), el('div', { class: 'actions' }, button('New baseline', runOther('deterministic'), 'quiet', active.status !== 'succeeded'), button('New model choice', runOther('model_choice'), 'quiet', active.status !== 'succeeded' || state.capabilities?.model_choice === false))));
  const content = el('div', {}, heading('03 / Compare & refine', recipe.title, 'Keep what belongs. Replace what doesn’t. Refinements create new proposals and preserve the original.', button('Back to workbench', () => navigate(`#/recipes/${recipe.id}`), 'quiet')), controls, el('div', { class: proposals.length > 1 ? 'compare-grid' : '' }, ...proposals.map(proposal => proposalPanel(proposal, checkpoint, recipe))), el('div', { id: 'poll-status', class: 'inline-note', role: 'status' }));
  if (proposals.length === 2 && proposals.every(p => p.status === 'succeeded')) {
    const [left, right] = proposals.map(p => p.items.map(item => item.reference));
    const kept = right.filter(ref => left.includes(ref));
    const added = proposals[1].items.filter(item => !left.includes(item.reference));
    const removed = proposals[0].items.filter(item => !right.includes(item.reference));
    const moved = kept.filter(ref => left.indexOf(ref) !== right.indexOf(ref));
    content.append(panel('Selection changes', muted('Right proposal compared with the left, using the same frozen candidates.'), actions(badge(`${kept.length} kept`), badge(`${added.length} added`), badge(`${removed.length} removed`), badge(`${moved.length} changed position`)), added.length ? muted(`Added: ${added.map(item => item.media.title).join(', ')}`) : null, removed.length ? muted(`Removed: ${removed.map(item => item.media.title).join(', ')}`) : null));
  }
  const feedback = await Promise.all(proposals.map(p => api(`/channel-feedback?proposal_id=${encodeURIComponent(p.id)}&limit=100`)));
  const saved = feedback.flatMap(list);
  if (saved.length) content.append(panel('Recorded feedback', el('div', { class: 'feedback-list' }, ...saved.map(item => el('p', {}, `${item.request.preference || 'Unranked'} · relevance ${item.request.relevance ?? '—'}/5 · cohesion ${item.request.cohesion ?? '—'}/5 · ${item.request.note || 'No note'}`)))));
  return content;
}
function proposalPanel(proposal, checkpoint, recipe) {
  const box = panel(null);
  const title = el('div', { class: 'panel-heading' }, el('h2', {}, modeLabel(proposal.mode)), badge(proposal.status.toUpperCase(), proposal.status !== 'succeeded'));
  box.append(title, muted(`Proposal ${proposal.id.slice(-8)} · recipe revision ${proposal.recipe_revision}`));
  if (proposal.parent_id) box.append(muted(`Forked from ${proposal.parent_id.slice(-8)}. Candidate checkpoint reused; no new retrieval.`));
  if (!terminal.has(proposal.status)) { box.append(el('div', { class: 'run-card' }, 'This proposal is running. Updates stop automatically after two minutes; you can check again without starting another run.'), actions(button('Check now', render, 'quiet'), button('Stop updates', () => { stopPolling(); notify('Automatic updates stopped. The proposal may still be running on the server.'); }, 'quiet'), button('Cancel proposal', async () => { await api(`/channel-proposals/${proposal.id}/cancel`, 'POST', {}); await render(); }, 'danger'))); return box; }
  if (proposal.status !== 'succeeded') { box.append(empty(proposal.status === 'failed' ? 'Proposal failed' : 'Proposal cancelled', proposal.error || 'No accepted selection was produced. Saved channels were not changed.')); return box; }
  const draft = editFor(proposal);
  const rows = el('div', { class: 'media-list' });
  const draftNotice = el('p', { class: 'inline-note' });
  const previewArea = el('div');
  function changed() { draft.dirty = true; state.previews.delete(proposal.id); previewArea.replaceChildren(); drawRows(); }
  function drawRows() {
    draftNotice.textContent = draft.dirty ? 'Unsaved refinement. Create a refined proposal before previewing a channel.' : 'Locks preserve membership. Inherited locks stay with this proposal family. Moving a title changes its proposed order.';
    rows.replaceChildren(...draft.items.map((reference, index) => {
      const candidate = checkpoint.rows.find(row => row.reference === reference);
      if (!candidate) return muted(`Missing checkpoint reference ${reference}; saving will be rejected.`);
      const selected = proposal.items.find(item => item.reference === reference) || candidate;
      const replacement = select([['', 'Replace with…'], ...checkpoint.rows.filter(row => !draft.items.includes(row.reference) && !draft.excluded.has(row.reference)).map(row => [row.reference, row.media.title])]);
      replacement.setAttribute('aria-label', `Replace ${candidate.media.title}`); replacement.disabled = draft.locked.has(reference);
      replacement.addEventListener('change', () => { if (!replacement.value) return; draft.excluded.add(reference); draft.items[index] = replacement.value; changed(); });
      const inheritedLock = proposal.locked_refs.includes(reference);
      const lock = button(inheritedLock ? 'Inherited lock' : draft.locked.has(reference) ? 'Unlock' : 'Lock', () => { draft.locked.has(reference) ? draft.locked.delete(reference) : draft.locked.add(reference); changed(); }, 'quiet', inheritedLock);
      lock.setAttribute('aria-pressed', String(draft.locked.has(reference)));
      const up = button('↑', () => { [draft.items[index - 1], draft.items[index]] = [draft.items[index], draft.items[index - 1]]; changed(); }, 'quiet', index === 0); up.setAttribute('aria-label', `Move ${candidate.media.title} earlier`);
      const down = button('↓', () => { [draft.items[index + 1], draft.items[index]] = [draft.items[index], draft.items[index + 1]]; changed(); }, 'quiet', index === draft.items.length - 1); down.setAttribute('aria-label', `Move ${candidate.media.title} later`);
      const row = mediaRow(selected, index, el('div', { class: 'stack' }, actions(lock, up, down), replacement)); row.classList.toggle('locked', draft.locked.has(reference)); return row;
    }));
  }
  drawRows();
  async function fork(mode) {
    const result = await api(`/channel-proposals/${proposal.id}/fork`, 'POST', { expected_parent_hash: proposal.selection_hash, mode, locked_refs: [...draft.locked], excluded_refs: [...draft.excluded], items: mode === 'manual' ? draft.items : null });
    state.edits.delete(proposal.id);
    state.previews.delete(proposal.id);
    navigate(`#/compare/${result.id}/${proposal.id}`);
  }
  box.append(rows, draftNotice, actions(button('Save refined proposal', () => fork('manual'), 'primary'), button('Rerun with locks', () => fork('model_choice'), 'quiet', state.capabilities?.model_choice === false), button('Reset edits', () => { state.edits.delete(proposal.id); render(); }, 'quiet')));
  if (proposal.alternates.length) box.append(el('details', {}, el('summary', {}, `${proposal.alternates.length} alternates`), proposal.alternates.map((row, index) => mediaRow(row, index))));
  box.append(el('details', {}, el('summary', {}, 'Grounding & provenance'), muted(`Candidate checkpoint ${proposal.candidate_id}`), el('code', {}, `Selection ${proposal.selection_hash}`), muted('Titles and factual summaries come from the immutable snapshot. Feedback is personal judgement.')));
  box.append(el('div', { class: 'divider' }), feedbackForm(proposal), el('div', { class: 'divider' }), el('h3', {}, 'Make this a channel'), muted('Preview rechecks the accepted proposal against current library state. Save creates a stopped channel; it does not start playback.'), button('Preview channel', async () => {
    if (draft.dirty) throw new Error('Save the refined proposal first, or reset your edits to preview the original.');
    const snapshot = state.snapshots.find(s => s.id === checkpoint.snapshot_id) || await api(`/lab/snapshots/${checkpoint.snapshot_id}`);
    const preview = await previewChannel(proposal, recipe, snapshot); state.previews.set(proposal.id, { preview, command: crypto.randomUUID() }); drawPreview(previewArea, proposal);
  }, 'quiet'), previewArea);
  if (state.previews.has(proposal.id)) drawPreview(previewArea, proposal);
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
async function previewChannel(proposal, recipe, snapshot) {
  try { return await api('/channels/preview', 'POST', { title: recipe.title, library_id: snapshot.library_id, source: { kind: 'proposal', proposal_id: proposal.id }, policy: proposal.policy }); }
  catch (error) { if (error.status === 404) throw new Error('Channel preview is unavailable on this server. Your proposal is saved; channel saving requires the shared channel service.'); throw error; }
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
  if (definition.revision !== saved.revision) throw new Error('The channel revision changed before readback completed. Inspect the channel in desktop.');
  if (session.channel_id !== saved.id || session.lineup?.definition_revision !== saved.revision || session.lineup.content_hash !== await expectedLineupHash(record.preview) || canonicalJSON(session.lineup.entries) !== canonicalJSON(record.preview.entries)) throw new Error('The saved lineup differs from the accepted preview hash or ordered entries. Inspect the channel before starting it.');
  if (session.status !== 'paused' || session.ticket !== null) throw new Error('The channel is no longer stopped. Another client may have started it before readback completed.');
  return definition;
}
function drawPreview(container, proposal) {
  const record = state.previews.get(proposal.id); if (!record) return;
  const { preview } = record;
  async function saveAndVerify() {
    if (editFor(proposal).dirty) throw new Error('This preview no longer matches your edits. Save a refined proposal and preview again.');
    if (!record.savedDefinition) record.savedDefinition = await saveChannel(preview, record.command);
    try {
      const channel = await verifySavedChannel(record);
      state.previews.delete(proposal.id);
      container.replaceChildren(el('div', { class: 'saved' }, el('strong', {}, 'Channel saved and verified.'), el('p', {}, `${channel.preview.entries.length} entries read back with the accepted content hash. The session is paused. Open Ferrex desktop and explicitly Start or Resume when you’re ready.`), el('code', {}, `Channel ${channel.id} · revision ${channel.revision}`), el('p', {}, el('code', {}, channel.preview.content_hash))));
    } catch (error) {
      const id = record.savedDefinition?.id || 'unknown';
      container.replaceChildren(el('div', { class: 'notice error' }, el('strong', {}, 'Save returned, but readback is not verified.'), el('p', {}, `Channel ${id} may already be saved. ${error.message}`), button('Retry saved-channel verification', saveAndVerify, 'quiet')));
      notify('Channel readback needs attention. Retry verification before creating another channel.', true);
    }
  }
  if (record.savedDefinition) {
    container.replaceChildren(el('div', { class: 'panel preview' }, muted(`Channel ${record.savedDefinition.id || 'unknown'} was returned by Save. Verify it without issuing another save.`), button('Verify saved channel', saveAndVerify, 'primary')));
    return;
  }
  container.replaceChildren(el('div', { class: 'panel preview' }, el('h3', {}, 'Ready for review'), muted(`${preview.entries?.length ?? 0} concrete entries · stopped on save`), ...(preview.warnings || []).map(warning => muted(typeof warning === 'string' ? warning : JSON.stringify(warning))), el('details', {}, el('summary', {}, 'Inspect exact preview entries'), ...(preview.entries || []).map((entry, index) => muted(`${index + 1}. ${entry.title || JSON.stringify(entry)}`))), el('code', {}, preview.content_hash), el('div', { class: 'divider' }), button('Save stopped channel', saveAndVerify, 'primary')));
}
function startPolling() {
  if (!state.compare.some(proposal => !terminal.has(proposal.status))) return;
  const poll = { count: 0, stopped: false, timer: null, deadline: Date.now() + 120000 }; state.poll = poll;
  const tick = async () => {
    if (poll.stopped || !state.token) return;
    try {
      const updated = await Promise.all(state.compare.map(proposal => terminal.has(proposal.status) ? proposal : api(`/channel-proposals/${proposal.id}`)));
      if (poll.stopped) return;
      state.compare = updated; poll.count += 1;
      if (updated.every(proposal => terminal.has(proposal.status))) { await render(); return; }
      if ($('poll-status')) $('poll-status').textContent = `Checking proposals · ${updated.map(p => p.status).join(' / ')} · update ${poll.count} of 60`;
      if (poll.count >= 60 || Date.now() >= poll.deadline) { stopPolling(); notify('Automatic updates paused after two minutes. Use Check now to read the latest server status.'); return; }
      poll.timer = setTimeout(tick, 2000);
    } catch (error) { stopPolling(); notify(`Updates paused: ${error.message}`, true); }
  };
  poll.timer = setTimeout(tick, 2000);
}
window.addEventListener('hashchange', () => { clearNotice(); render(); });
window.addEventListener('pagehide', stopPolling);
render();
