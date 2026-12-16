<script lang="ts">
  // The shape of what is loading, so nothing jumps when it arrives: a detail
  // page's head, chips and first card, or a list's rows. One line under it
  // says what; base.css keeps it hidden for its first 150ms.
  let {
    shape = 'list',
    what,
    rows = 3,
  }: {
    shape?: 'detail' | 'list'
    /** What is loading, in a phrase: "the review", "sessions". */
    what: string
    /** How many rows a list shows. */
    rows?: number
  } = $props()

  // Lines of different lengths read as text; the same length reads as a table.
  const LINES = [
    [55, 35],
    [70, 28],
    [48, 38],
  ]
</script>

<div class="ph" data-placeholder aria-busy="true">
  {#if shape === 'detail'}
    <div class="ph-row" aria-hidden="true">
      <span class="ph-box" style="width: 28px"></span>
      <span class="ph-lines"><span class="ph-box t" style="width: 62%"></span><span class="ph-box" style="width: 40%"></span></span>
    </div>
    <div class="ph-chips" aria-hidden="true">
      <span class="ph-box ph-chip"></span><span class="ph-box ph-chip" style="width: 70px"></span><span class="ph-box ph-chip" style="width: 110px"></span>
    </div>
    <div class="ph-card" aria-hidden="true">
      <span class="ph-box h" style="width: 30%"></span>
      <span class="ph-box" style="width: 94%"></span>
      <span class="ph-box" style="width: 80%"></span>
    </div>
  {:else}
    {#each { length: rows }, i}
      {@const [a, b] = LINES[i % LINES.length]}
      <div class="ph-row" aria-hidden="true">
        <span class="ph-box" style="width: 24px"></span>
        <span class="ph-lines"><span class="ph-box t" style="width: {a}%"></span><span class="ph-box" style="width: {b}%"></span></span>
      </div>
    {/each}
  {/if}
  <p class="ph-what" role="status"><span class="ph-ring" aria-hidden="true"></span>Loading {what}</p>
</div>
