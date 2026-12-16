import { cpSync, existsSync, mkdirSync, readFileSync, statSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath, URL } from 'node:url'
import { defineConfig, type Plugin } from 'vite'
import vue from '@vitejs/plugin-vue'
import AutoImport from 'unplugin-auto-import/vite'
import Components from 'unplugin-vue-components/vite'
import { NaiveUiResolver } from 'unplugin-vue-components/resolvers'

const MIME_BY_EXT: Record<string, string> = {
  '.js': 'application/javascript; charset=utf-8',
  '.mjs': 'application/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.svg': 'image/svg+xml',
  '.wasm': 'application/wasm',
}

/** 轻量 Cesium 静态资源插件：开发期直出 /cesium/*，构建期仅拷贝地形渲染所需的精简资源（~4MB） */
function cesiumStaticAssets(): Plugin {
  const cesiumBuildDir = fileURLToPath(
    new URL('./node_modules/@cesium/engine/Build', import.meta.url),
  )
  let outDir = fileURLToPath(new URL('./dist', import.meta.url))
  let shouldCopyOnClose = false

  return {
    name: 'smk-cesium-assets',
    configResolved(cfg) {
      outDir = path.resolve(cfg.root, cfg.build.outDir)
      shouldCopyOnClose = cfg.command === 'build' && !process.env.VITEST
    },
    configureServer(server) {
      server.middlewares.use('/cesium', (req, res, next) => {
        const cleanPath = decodeURIComponent((req.url ?? '').split('?')[0] ?? '').replace(/^\/+/, '')
        if (!cleanPath || cleanPath.includes('..')) {
          next()
          return
        }
        const target = path.join(cesiumBuildDir, cleanPath)
        if (!existsSync(target) || !statSync(target).isFile()) {
          next()
          return
        }
        const ext = path.extname(target).toLowerCase()
        res.setHeader('Content-Type', MIME_BY_EXT[ext] ?? 'application/octet-stream')
        res.end(readFileSync(target))
      })
    },
    closeBundle() {
      if (!shouldCopyOnClose) return
      const destRoot = path.join(outDir, 'cesium')
      mkdirSync(destRoot, { recursive: true })
      const entries = [
        'Workers',
        'Widgets',
        path.join('Assets', 'approximateTerrainHeights.json'),
        path.join('Assets', 'IAU2006_XYS'),
        path.join('Assets', 'Images'),
        path.join('Assets', 'Textures', 'NaturalEarthII'),
      ]
      for (const rel of entries) {
        const src = path.join(cesiumBuildDir, rel)
        const dst = path.join(destRoot, rel)
        if (existsSync(src)) {
          mkdirSync(path.dirname(dst), { recursive: true })
          cpSync(src, dst, { recursive: true, force: true })
        }
      }
    },
  }
}

export default defineConfig({
  define: {
    CESIUM_BASE_URL: JSON.stringify('/cesium/'),
  },
  plugins: [
    vue(),
    AutoImport({
      imports: ['vue', 'vue-router', 'pinia'],
      dts: 'src/auto-imports.d.ts',
    }),
    Components({
      resolvers: [NaiveUiResolver()],
      dts: 'src/components.d.ts',
    }),
    cesiumStaticAssets(),
  ],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  clearScreen: false,
  server: {
    port: 8828,
    strictPort: true,
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },
  test: {
    environment: 'jsdom',
    globals: true,
  },
})
