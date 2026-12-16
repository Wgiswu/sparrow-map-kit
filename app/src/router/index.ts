import { createRouter, createWebHashHistory } from 'vue-router'

export const router = createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: '/', redirect: '/map' },
    {
      path: '/map',
      name: 'MapWorkspace',
      component: () => import('@/views/MapWorkspace.vue'),
    },
    {
      path: '/tasks',
      name: 'Tasks',
      component: () => import('@/views/Tasks.vue'),
    },
    {
      path: '/datasets',
      name: 'Datasets',
      component: () => import('@/views/Datasets.vue'),
    },
    {
      path: '/sources',
      name: 'Sources',
      component: () => import('@/views/Sources.vue'),
    },
    {
      path: '/settings',
      name: 'Settings',
      component: () => import('@/views/Settings.vue'),
    },
    {
      path: '/about',
      name: 'About',
      component: () => import('@/views/About.vue'),
    },
  ],
})
