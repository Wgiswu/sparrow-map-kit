import { createApp } from 'vue'
import { createPinia } from 'pinia'
import App from './App.vue'
import { router } from './router'
import { notifyError, toAppError } from './api/error'
import { logFrontend } from './api/system'
import './styles/main.css'

const app = createApp(App)
app.use(createPinia())
app.use(router)

app.config.errorHandler = (err) => {
  const appErr = notifyError(err)
  void logFrontend('error', `[${appErr.code}] ${appErr.message}: ${appErr.detail ?? ''}`).catch(
    () => {},
  )
}

window.addEventListener('unhandledrejection', (ev) => {
  const appErr = toAppError(ev.reason)
  notifyError(appErr)
  void logFrontend('error', `unhandledrejection: [${appErr.code}] ${appErr.message}`).catch(
    () => {},
  )
})

app.mount('#app')
