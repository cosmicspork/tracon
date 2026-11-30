// For `bun test`: .svelte files compiled for the server, so a test renders a
// component to HTML with `svelte/server`.
//
// The compiler is imported up front and `setup` stays synchronous: Bun does
// not wait for an async `setup`, so a loader registered after an `await` can
// miss the first .svelte imports, which then load as bare file paths
// ("component is not a function").
import { plugin } from 'bun'
import { compile } from 'svelte/compiler'

plugin({
  name: 'svelte',
  setup(build) {
    build.onLoad({ filter: /\.svelte$/ }, async ({ path }) => ({
      contents: compile(await Bun.file(path).text(), { filename: path, generate: 'server' }).js.code,
      loader: 'js',
    }))
  },
})
