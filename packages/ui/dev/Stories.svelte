<script lang="ts">
  // Every component in @tracon/ui/svelte, in the states worth looking at.
  // The scheme switch at the top shows them in light and dark; `?theme=light`
  // or `?theme=dark` opens on one.
  import { applyTheme, type Theme } from '../theme'
  import { Banner, Card, Empty, Help, LoadGate, Row, SectionHeader, SectionNav, Segmented, SideButton, Toggle, WordDiff } from '../svelte/index.js'

  let theme = $state<Theme>((new URLSearchParams(location.search).get('theme') as Theme) || 'auto')
  $effect(() => applyTheme(theme))

  let choice = $state<'one' | 'two' | 'three'>('two')
  let on = $state(true)
  let off = $state(false)
  let dismissed = $state(false)
  let section = $state<'docs' | 'review' | 'settings'>('docs')
  let density = $state<'cozy' | 'compact'>('cozy')
</script>

<main>
  <header>
    <h1>@tracon/ui/svelte</h1>
    <Segmented
      label="Colour scheme"
      value={theme}
      options={[
        { value: 'auto', label: 'Match system' },
        { value: 'light', label: 'Light' },
        { value: 'dark', label: 'Dark' },
      ]}
      onchange={(t) => (theme = t)}
    />
  </header>

  <SectionHeader detail={3}>Row
    {#snippet aside()}<a href="#rows">all rows</a>{/snippet}
  </SectionHeader>
  <div class="rows" id="rows">
    <Row href="#open" title="Open">
      {#snippet lead()}<span class="dot ok"></span>{/snippet}
      <span class="t">A link row<small>personal · 12 calls · running</small></span>
      {#snippet actions()}<SideButton onclick={() => (dismissed = !dismissed)}>{dismissed ? 'undo' : 'dismiss'}</SideButton>{/snippet}
    </Row>
    <Row onclick={() => {}} expanded={false}>
      {#snippet lead()}<span class="dot"></span>{/snippet}
      <span class="t">A button row, full width with no side buttons<small>work · 1 call</small></span>
    </Row>
    <Row href="#plugin" minHeight={52}>
      <span class="t">A plugin page<small>workboard 0.4.0 · personal</small></span>
      {#snippet actions()}<SideButton href="#work" label="Open on work">work</SideButton><SideButton href="#ops" label="Open on ops">ops</SideButton>{/snippet}
    </Row>
    <Row off>
      <span class="t">Not available<small>not offered on any channel</small></span>
    </Row>
  </div>

  <SectionHeader detail={6}>Row tones</SectionHeader>
  <div class="rows">
    {#each ['wait', 'run', 'ok', 'crit', 'dim', 'none'] as const as tone (tone)}
      <Row href="#{tone}" {tone}><span class="t">tone="{tone}"<small>a 3px bar plus a wash</small></span></Row>
    {/each}
  </div>

  <SectionHeader>Banner</SectionHeader>
  <Banner detail="every external agent's calls on it are refused">broker access stopped on personal
    {#snippet action()}<button class="lnk" type="button">Start broker access</button>{/snippet}
  </Banner>
  <Banner tone="crit" role="alert" detail="database is locked">Could not load plugins</Banner>
  <Banner tone="ok">Hub reconnected</Banner>
  <Banner tone="dim" detail="local sessions continue">Hub unavailable</Banner>

  <SectionHeader>Empty</SectionHeader>
  <Empty>Nothing has ended yet.</Empty>
  <Empty loading>Loading sessions…</Empty>
  <Empty>No sessions running. {#snippet action()}<a href="#start">Start one.</a>{/snippet}</Empty>

  <SectionHeader>Segmented</SectionHeader>
  <Segmented
    label="Example"
    value={choice}
    options={[
      { value: 'one', label: 'One' },
      { value: 'two', label: 'Two' },
      { value: 'three', label: 'Three' },
    ]}
    onchange={(v) => (choice = v)}
  />

  <SectionHeader>Toggle</SectionHeader>
  <div class="toggles">
    <Toggle checked={on} title="Open the window at launch" hint="Off: menu bar only." onchange={(v) => (on = v)} />
    <Toggle checked={off} title="Hide the dock icon while closed" onchange={(v) => (off = v)} />
  </div>

  <SectionHeader>LoadGate</SectionHeader>
  <LoadGate status={{ loaded: false, error: null }} what="work">rows</LoadGate>
  <LoadGate status={{ loaded: false, error: 'database is locked' }} what="work" onretry={() => {}}>rows</LoadGate>
  <LoadGate status={{ loaded: true, error: 'connection reset' }} what="work"><Empty>The last answer, kept under the error.</Empty></LoadGate>

  <SectionHeader>WordDiff</SectionHeader>
  <WordDiff before="Rotate the gateway signing key before the March expiry." after="Rotate the gateway signing key before the 14 March expiry, then publish it." />
  <WordDiff before="unchanged" after="unchanged" />

  <SectionHeader>Page head, toolbar and crumb</SectionHeader>
  <div class="crumb"><a class="lnk" href="#docs">‹ Documents</a><span>guide · personal</span></div>
  <div class="phead">
    <h1 class="h4">Tasks <b>4 open · 1 in session</b></h1>
    <span class="grow"></span>
    <a class="btn p" href="#new">New task</a>
  </div>
  <div class="toolbar">
    <input class="input grow" type="search" placeholder="Search tasks" aria-label="Search tasks" />
    <label class="pick"><span>channel</span><select class="select" aria-label="Channel"><option>personal</option><option>work</option></select></label>
  </div>

  <SectionHeader>SectionNav</SectionHeader>
  <SectionNav
    label="Sections"
    value={section}
    sections={[
      { value: 'docs', label: 'Documents', count: 12 },
      { value: 'review', label: 'Review', count: 2, wait: true },
      { value: 'settings', label: 'Settings' },
    ]}
    onchange={(v) => (section = v)}
  >
    <label class="pick"><span>sort</span><select class="select" aria-label="Sort"><option>newest</option></select></label>
  </SectionNav>

  <SectionHeader>Queue rows and answer slots</SectionHeader>
  <div class="rows">
    <div class="qrow gutter tone-wait">
      <span class="age">4m</span><span class="gi" aria-hidden="true">?</span>
      <div><div class="ti"><em>Approval</em>Merge pull request #418</div><div class="qrow-meta"><span>personal</span><span class="chip solid">3 files</span><span>tracon</span></div></div>
      <div class="side"><div class="slots"><span class="slot"><a class="lnk" href="#a">Open</a></span><span class="slot"><button class="btn d">Reject</button></span><span class="slot"><button class="btn p">Allow</button></span><div class="extra"><button class="lnk">For this session</button></div></div></div>
    </div>
    <div class="qrow gutter tone-wait">
      <span class="age">1h</span><span class="gi" aria-hidden="true">!</span>
      <div><div class="ti"><em>Issue draft</em>The export button does nothing</div><div class="qrow-meta"><span>→ cosmicspork/tracon</span></div></div>
      <div class="side"><div class="slots"><span class="slot"><a class="lnk" href="#i">Open</a></span><span class="slot"></span><span class="slot"><button class="btn p">Publish</button></span></div></div>
    </div>
    <a class="qrow gutter tone-run" href="#s">
      <span class="age">12m</span><span class="gi" aria-hidden="true">›</span>
      <div><div class="ti">A row that is one link<span class="sid">01a2b3c4</span></div><div class="qrow-meta"><span>running</span><span>opus</span></div></div>
      <div class="side">2.1k tokens</div>
    </a>
  </div>

  <SectionHeader>Fields and controls</SectionHeader>
  <div class="fgrid">
    <label class="field"><span>Name</span><input class="input" value="homelab" /><small>What the node is called.</small></label>
    <label class="field"><span>Runtime</span><select class="select"><option>podman</option><option>apple</option></select></label>
    <label class="field wide"><span>Notes</span><textarea class="input" rows="2">Kept for the next session.</textarea></label>
  </div>
  <div class="fgrid three">
    <label class="field"><span>Memory</span><input class="input mono" value="4G" /></label>
    <label class="field"><span>CPUs</span><input class="input mono" value="2" /></label>
    <label class="field"><span>Disk</span><input class="input mono" placeholder="unset" /></label>
  </div>
  <div class="toggles">
    <label class="toggle"><input class="ck" type="checkbox" checked /><span><b>Push to this device</b><small>A themed checkbox (.ck).</small></span></label>
    <label class="toggle"><input class="ck" type="checkbox" /><span><b>Hide the dock icon</b></span></label>
  </div>

  <SectionHeader>Cards</SectionHeader>
  <div class="card">
    <div class="chead"><b>Nodes</b><span class="scope">every node</span><span class="acts"><button class="lnk">Refresh</button></span></div>
    <dl class="kv two"><dt>Version</dt><dd>0.72.0</dd><dt>Uptime</dt><dd>3d 4h</dd><dt>Runtime</dt><dd>podman</dd><dt>Sessions</dt><dd>2 of 4</dd></dl>
    <div class="sub">
      <span class="lbl-caps">Import</span>
      <div class="toolbar"><input class="input grow" placeholder="A path or a URL" /><label class="pick"><span>kind</span><select class="select"><option>guide</option></select></label><button class="btn">Import</button></div>
      <Segmented compact label="Density" value={density} options={[{ value: 'cozy', label: 'cozy' }, { value: 'compact', label: 'compact' }]} onchange={(v) => (density = v)} />
    </div>
  </div>
  <details class="card" open>
    <summary class="chead"><b>Outcome</b><span class="scope">PR #418 merged</span></summary>
    <dl class="kv"><dt>Checks</dt><dd>pass on the latest commit</dd><dt>Branch</dt><dd>claude/fix-export</dd></dl>
  </details>
  <details class="card">
    <summary class="chead"><b>Calls to the node</b><span class="scope">12</span></summary>
    <p>Folded.</p>
  </details>
  <Card title="Administrator access" note="Who can change this node." scope="this node">
    {#snippet actions()}<button class="lnk">Lock</button>{/snippet}
    <p class="note">The Svelte Card: a .card with its head.</p>
  </Card>
  <Card title="Unlocked" tone="run"><p class="note">tone="run": the bar and the wash.</p></Card>
  <Card title="Refused" tone="crit"><p class="note">tone="crit"</p></Card>
  <p>Help beside a label <Help label="About help">Explanation a screen does not need to show to be used.</Help></p>

  <SectionHeader>Table</SectionHeader>
  <table class="dt">
    <thead><tr><th>Channel</th><th class="num">Sessions</th><th class="num">Tokens</th></tr></thead>
    <tbody>
      <tr><td>personal</td><td class="num">14</td><td class="num">1.2M</td></tr>
      <tr><td>work</td><td class="num">3</td><td class="num">210k</td></tr>
    </tbody>
  </table>

  <SectionHeader>Steps and a code box</SectionHeader>
  <ol class="steps">
    <li class="step done"><span class="si">✓</span><span class="tx"><span class="st">Install the node</span></span></li>
    <li class="step now"><span class="si"><span class="sn">2</span></span><span class="tx"><span class="st">Compare the code</span><span class="sd">on the node you are enrolling</span></span></li>
    <li class="step bad"><span class="si">✕</span><span class="tx"><span class="st">Sign in</span><span class="sd">the passkey was refused</span></span></li>
    <li class="step"><span class="si"><span class="sn">4</span></span><span class="tx"><span class="st">Done</span></span></li>
  </ol>
  <div class="codebox" aria-label="Code to compare"><span class="lbl-caps">Code</span><b>BCDF-GHJK</b></div>

  <SectionHeader>A decision page</SectionHeader>
  <div class="decision-page">
    <div class="head">
      <span class="bar"></span><span class="mono">4m</span>
      <span class="t"><em>Approval</em> Merge pull request #418<small>personal · 2h left</small></span>
    </div>
    <dl class="kv"><dt>Asked by</dt><dd class="m">session 01a2b3c4</dd><dt>Tool</dt><dd>forge_merge</dd></dl>
    <section class="doc"><div class="dochead"><span>Body</span><button class="lnk">Source</button></div><pre class="src">Fixes #412.</pre></section>
    <details class="request"><summary>Full request</summary><pre>{'{ "pr": 418 }'}</pre></details>
    <div class="decide"><input placeholder="Reason (optional)" /><button class="btn d">Reject</button><button class="btn p">Allow</button></div>
    <div class="head done">
      <span class="bar"></span><span class="mono">1d</span>
      <span class="t"><em>Issue draft</em> Decided<small>published</small></span>
    </div>
  </div>
</main>

<style>
  main {
    max-width: 760px;
    margin: 0 auto;
    padding: 24px 16px 64px;
    display: grid;
    gap: 10px;
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  h1 {
    font: 600 18px var(--sans);
    margin: 0;
  }
  .rows {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--dim);
  }
  .dot.ok {
    background: var(--ok);
  }
  .rows .t {
    display: grid;
    gap: 2px;
    min-width: 0;
    font-weight: 500;
  }
  .rows .t small {
    font: 12px var(--mono);
    color: var(--dim);
  }
</style>
