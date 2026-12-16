// Documents can arrive from agents and mesh peers. Keep Markdown's generated
// markup, but treat embedded HTML and URL attributes as untrusted input.
import { Marked, marked, type Tokens } from 'marked'

marked.setOptions({ gfm: true, breaks: false })

export function escapeHtml(value: string): string {
  return value.replace(/[&<>"']/g, (c) => ({
    '&': '&amp;',
    '<': '&lt;',
    '>': '&gt;',
    '"': '&quot;',
    "'": '&#39;',
  })[c] as string)
}

export function safeUrl(value: string, image = false): string | null {
  const href = value.trim()
  // Browsers ignore ASCII whitespace/control characters around schemes. Use a
  // compact copy for the decision while retaining the original safe URL.
  const compact = href.replace(/[\u0000-\u0020\u007f]/g, '')
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(compact)?.[1]?.toLowerCase()
  if (scheme && !['http', 'https', ...(image ? [] : ['mailto'])].includes(scheme)) return null
  return escapeHtml(href)
}

function link(text: string, href: string, title?: string | null, aside = false): string {
  const clean = safeUrl(href)
  if (clean === null) return text
  const target = aside ? ' target="_blank" rel="noopener noreferrer"' : ''
  return `<a href="${clean}"${title ? ` title="${escapeHtml(title)}"` : ''}${target}>${text}</a>`
}

marked.use({
  renderer: {
    html({ text }: Tokens.HTML | Tokens.Tag) {
      return escapeHtml(text)
    },
    link({ href, title, tokens }: Tokens.Link) {
      return link(this.parser.parseInline(tokens), href, title)
    },
    image({ href, title, text, tokens }: Tokens.Image) {
      if (tokens) text = this.parser.parseInline(tokens, this.parser.textRenderer)
      const clean = safeUrl(href, true)
      if (clean === null) return escapeHtml(text)
      return `<img src="${clean}" alt="${escapeHtml(text)}"${title ? ` title="${escapeHtml(title)}"` : ''}>`
    },
  },
})

export function render(md: string): string {
  return marked.parse(md, { async: false }) as string
}

// An agent's account of its work is read with no network, like its pages: an
// image would be a request to wherever the agent pointed it, from the
// operator's browser and outside the session's egress. It is named instead.
const offline = new Marked({ gfm: true, breaks: false })
offline.use({
  renderer: {
    html({ text }: Tokens.HTML | Tokens.Tag) {
      return escapeHtml(text)
    },
    link({ href, title, tokens }: Tokens.Link) {
      return link(this.parser.parseInline(tokens), href, title)
    },
    image({ title, text, tokens }: Tokens.Image) {
      if (tokens) text = this.parser.parseInline(tokens, this.parser.textRenderer)
      const label = text || title || 'image'
      return `<span class="no-fetch">[${escapeHtml(label)}]</span>`
    },
  },
})

export function renderWithoutFetching(md: string): string {
  return offline.parse(md, { async: false }) as string
}

// A session's messages, in its log: an agent's or the operator's words, read
// without fetching anything, as shown work is. A single newline stays a line
// break, as it was when the log showed them as plain text, and a link opens
// beside the session (on the desktop app, in the host's browser) rather than
// navigating the log away.
const message = new Marked({ gfm: true, breaks: true })
message.use({
  renderer: {
    html({ text }: Tokens.HTML | Tokens.Tag) {
      return escapeHtml(text)
    },
    link({ href, title, tokens }: Tokens.Link) {
      return link(this.parser.parseInline(tokens), href, title, true)
    },
    image({ title, text, tokens }: Tokens.Image) {
      if (tokens) text = this.parser.parseInline(tokens, this.parser.textRenderer)
      const label = text || title || 'image'
      return `<span class="no-fetch">[${escapeHtml(label)}]</span>`
    },
  },
})

export function renderMessage(md: string): string {
  return message.parse(md, { async: false }) as string
}

/**
 * A one-line message from the node or a forge, escaped, with its `code`
 * spans set as code: the only Markdown such lines use, and the backticks
 * read as noise when shown raw.
 */
export function codeSpans(text: string): string {
  return escapeHtml(text).replace(/`([^`\n]+)`/g, '<code>$1</code>')
}

/**
 * One line of Markdown as a preview shows it, folded: its block marks (a
 * heading's `#`, a list's `-` or `1.`, a quote's `>`) dropped and its inline
 * Markdown kept. Code spans stay code; emphasis and links become their text,
 * since a link inside a row that opens on a click would only get in the way.
 */
export function previewLine(line: string): string {
  const bare = line.trim().replace(/^(?:#{1,6}\s+|>\s?|[-*+]\s+(?:\[[ xX]\]\s+)?|\d+[.)]\s+)/, '')
  // Odd pieces are code spans, kept as they are; the rest loses its marks.
  return bare
    .split(/`([^`\n]+)`/)
    .map((piece, i) =>
      i % 2
        ? `<code>${escapeHtml(piece)}</code>`
        : escapeHtml(
            piece
              .replace(/!?\[([^\]\n]*)\]\([^)\n]*\)/g, '$1')
              .replace(/(\*\*|__)(?=\S)(.*?\S)\1/g, '$2')
              .replace(/(^|[^\w*])([*_])(?=\S)([^*_]*?\S)\2(?![\w*])/g, '$1$3'),
          ),
    )
    .join('')
}

// What a forge shows of a pull or merge request's description, previewed
// before it is sent: Markdown with a single newline kept as a break, as
// GitHub and GitLab render one there, and nothing fetched. The forges allow
// some HTML; of it only the bare `<details>` and `<summary>` tags are kept,
// since the node folds the agent's text in them (`[review] generated_details`)
// and the fold is what the preview has to show. Every other tag, and any
// attribute, is shown as the text it is.
const FOLD = /&lt;(\/?)(details|summary)&gt;/gi
function forgeHtml(text: string): string {
  return escapeHtml(text).replace(FOLD, (_, close: string, tag: string) => `<${close}${tag.toLowerCase()}>`)
}
const forge = new Marked({ gfm: true, breaks: true })
forge.use({
  renderer: {
    html({ text }: Tokens.HTML | Tokens.Tag) {
      return forgeHtml(text)
    },
    link({ href, title, tokens }: Tokens.Link) {
      return link(this.parser.parseInline(tokens), href, title, true)
    },
    image({ title, text, tokens }: Tokens.Image) {
      if (tokens) text = this.parser.parseInline(tokens, this.parser.textRenderer)
      const label = text || title || 'image'
      return `<span class="no-fetch">[${escapeHtml(label)}]</span>`
    },
  },
})

export function renderForge(md: string): string {
  return forge.parse(md, { async: false }) as string
}
