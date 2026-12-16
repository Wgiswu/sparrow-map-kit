import type { AreaSpec, Datum, RegionItem } from '@/api/types'

/**
 * 判断行政区划节点的原生坐标基准：
 * - 全球范围 (`global`) 使用标准 WGS84；
 * - 中国行政区划（来自阿里云 DataV GeoAtlas / 同源离线索引）原生为 GCJ-02。
 */
export function regionItemDatum(item: Pick<RegionItem, 'adcode'>): Datum {
  return item.adcode === 'global' ? 'WGS84' : 'GCJ02'
}

export const GLOBAL_REGION: RegionItem = {
  adcode: 'global',
  name: '全球范围',
  level: 'global',
  center: [0.0, 15.0],
  bbox: [-180, -85.0511, 180, 85.0511],
  childrenNum: 0,
  parentAdcode: null,
}

export const CHINA_REGION: RegionItem = {
  adcode: '100000',
  name: '中国全境',
  level: 'country',
  center: [104.195, 35.861],
  bbox: [73.499, 3.86, 135.085, 53.56],
  childrenNum: 34,
  parentAdcode: null,
}

/**
 * 离线回退用中国 34 个省级行政区与代表性地市/区县索引。
 * 在桌面端在线状态下优先从后端 DataV GeoAtlas 获取全量省/市/区县级联与真实边界并缓存至本地；
 * 断网或浏览器预览模式下自动无缝回退到此内置索引。
 */
export const CHINA_PROVINCES_FALLBACK: RegionItem[] = [
  { adcode: '110000', name: '北京市', level: 'province', center: [116.405, 39.905], bbox: [115.42, 39.44, 117.51, 41.06], childrenNum: 16, parentAdcode: '100000' },
  { adcode: '120000', name: '天津市', level: 'province', center: [117.19, 39.126], bbox: [116.7, 38.56, 118.06, 40.25], childrenNum: 16, parentAdcode: '100000' },
  { adcode: '130000', name: '河北省', level: 'province', center: [114.502, 38.045], bbox: [113.45, 36.05, 119.85, 42.62], childrenNum: 11, parentAdcode: '100000' },
  { adcode: '140000', name: '山西省', level: 'province', center: [112.549, 37.857], bbox: [110.23, 34.58, 114.56, 40.74], childrenNum: 11, parentAdcode: '100000' },
  { adcode: '150000', name: '内蒙古自治区', level: 'province', center: [111.671, 40.818], bbox: [97.17, 37.4, 126.07, 53.33], childrenNum: 12, parentAdcode: '100000' },
  { adcode: '210000', name: '辽宁省', level: 'province', center: [123.429, 41.797], bbox: [118.84, 38.72, 125.79, 43.49], childrenNum: 14, parentAdcode: '100000' },
  { adcode: '220000', name: '吉林省', level: 'province', center: [125.325, 43.887], bbox: [121.63, 40.86, 131.32, 46.3], childrenNum: 9, parentAdcode: '100000' },
  { adcode: '230000', name: '黑龙江省', level: 'province', center: [126.642, 45.757], bbox: [121.18, 43.43, 135.09, 53.56], childrenNum: 13, parentAdcode: '100000' },
  { adcode: '310000', name: '上海市', level: 'province', center: [121.473, 31.232], bbox: [120.86, 30.68, 122.0, 31.87], childrenNum: 16, parentAdcode: '100000' },
  { adcode: '320000', name: '江苏省', level: 'province', center: [118.767, 32.042], bbox: [116.36, 30.76, 121.95, 35.13], childrenNum: 13, parentAdcode: '100000' },
  { adcode: '330000', name: '浙江省', level: 'province', center: [120.154, 30.287], bbox: [118.02, 27.14, 122.95, 31.18], childrenNum: 11, parentAdcode: '100000' },
  { adcode: '340000', name: '安徽省', level: 'province', center: [117.283, 31.861], bbox: [114.88, 29.39, 119.64, 34.65], childrenNum: 16, parentAdcode: '100000' },
  { adcode: '350000', name: '福建省', level: 'province', center: [119.306, 26.075], bbox: [115.85, 23.54, 120.72, 28.31], childrenNum: 9, parentAdcode: '100000' },
  { adcode: '360000', name: '江西省', level: 'province', center: [115.892, 28.676], bbox: [113.57, 24.49, 118.48, 30.08], childrenNum: 11, parentAdcode: '100000' },
  { adcode: '370000', name: '山东省', level: 'province', center: [117.001, 36.676], bbox: [114.79, 34.38, 122.71, 38.4], childrenNum: 16, parentAdcode: '100000' },
  { adcode: '410000', name: '河南省', level: 'province', center: [113.665, 34.758], bbox: [110.36, 31.38, 116.65, 36.37], childrenNum: 18, parentAdcode: '100000' },
  { adcode: '420000', name: '湖北省', level: 'province', center: [114.299, 30.584], bbox: [108.36, 29.03, 116.13, 33.28], childrenNum: 17, parentAdcode: '100000' },
  { adcode: '430000', name: '湖南省', level: 'province', center: [112.982, 28.194], bbox: [108.79, 24.64, 114.26, 30.13], childrenNum: 14, parentAdcode: '100000' },
  { adcode: '440000', name: '广东省', level: 'province', center: [113.281, 23.125], bbox: [109.66, 20.22, 117.32, 25.52], childrenNum: 21, parentAdcode: '100000' },
  { adcode: '450000', name: '广西壮族自治区', level: 'province', center: [108.32, 22.824], bbox: [104.45, 20.9, 112.06, 26.39], childrenNum: 14, parentAdcode: '100000' },
  { adcode: '460000', name: '海南省', level: 'province', center: [110.331, 20.032], bbox: [108.61, 18.15, 111.05, 20.16], childrenNum: 19, parentAdcode: '100000' },
  { adcode: '500000', name: '重庆市', level: 'province', center: [106.505, 29.533], bbox: [105.29, 28.16, 110.19, 32.2], childrenNum: 38, parentAdcode: '100000' },
  { adcode: '510000', name: '四川省', level: 'province', center: [104.066, 30.659], bbox: [97.35, 26.05, 108.55, 34.31], childrenNum: 21, parentAdcode: '100000' },
  { adcode: '520000', name: '贵州省', level: 'province', center: [106.713, 26.578], bbox: [103.6, 24.62, 109.59, 29.22], childrenNum: 9, parentAdcode: '100000' },
  { adcode: '530000', name: '云南省', level: 'province', center: [102.712, 25.041], bbox: [97.53, 21.14, 106.19, 29.25], childrenNum: 16, parentAdcode: '100000' },
  { adcode: '540000', name: '西藏自治区', level: 'province', center: [91.132, 29.66], bbox: [78.39, 26.85, 99.11, 36.48], childrenNum: 7, parentAdcode: '100000' },
  { adcode: '610000', name: '陕西省', level: 'province', center: [108.948, 34.263], bbox: [105.49, 31.7, 111.24, 39.58], childrenNum: 10, parentAdcode: '100000' },
  { adcode: '620000', name: '甘肃省', level: 'province', center: [103.824, 36.058], bbox: [92.34, 32.59, 108.71, 42.79], childrenNum: 14, parentAdcode: '100000' },
  { adcode: '630000', name: '青海省', level: 'province', center: [101.778, 36.623], bbox: [89.4, 31.59, 103.07, 39.2], childrenNum: 8, parentAdcode: '100000' },
  { adcode: '640000', name: '宁夏回族自治区', level: 'province', center: [106.278, 38.466], bbox: [104.28, 35.24, 107.65, 39.38], childrenNum: 5, parentAdcode: '100000' },
  { adcode: '650000', name: '新疆维吾尔自治区', level: 'province', center: [87.618, 43.793], bbox: [73.5, 34.33, 96.38, 49.18], childrenNum: 14, parentAdcode: '100000' },
  { adcode: '710000', name: '台湾省', level: 'province', center: [121.509, 25.044], bbox: [119.31, 21.89, 122.01, 25.3], childrenNum: 0, parentAdcode: '100000' },
  { adcode: '810000', name: '香港特别行政区', level: 'province', center: [114.173, 22.32], bbox: [113.83, 22.15, 114.44, 22.56], childrenNum: 18, parentAdcode: '100000' },
  { adcode: '820000', name: '澳门特别行政区', level: 'province', center: [113.549, 22.199], bbox: [113.52, 22.11, 113.6, 22.22], childrenNum: 8, parentAdcode: '100000' },
]

export const CHINA_CHILDREN_FALLBACK: Record<string, RegionItem[]> = {
  '100000': CHINA_PROVINCES_FALLBACK,
  '110000': [
    { adcode: '110101', name: '东城区', level: 'district', center: [116.416, 39.929], bbox: [116.38, 39.86, 116.45, 39.97], childrenNum: 0, parentAdcode: '110000' },
    { adcode: '110102', name: '西城区', level: 'district', center: [116.366, 39.912], bbox: [116.32, 39.87, 116.39, 39.97], childrenNum: 0, parentAdcode: '110000' },
    { adcode: '110105', name: '朝阳区', level: 'district', center: [116.486, 39.921], bbox: [116.36, 39.81, 116.64, 40.09], childrenNum: 0, parentAdcode: '110000' },
    { adcode: '110106', name: '丰台区', level: 'district', center: [116.287, 39.858], bbox: [116.13, 39.77, 116.46, 39.93], childrenNum: 0, parentAdcode: '110000' },
    { adcode: '110108', name: '海淀区', level: 'district', center: [116.298, 39.959], bbox: [116.05, 39.88, 116.38, 40.16], childrenNum: 0, parentAdcode: '110000' },
    { adcode: '110112', name: '通州区', level: 'district', center: [116.657, 39.91], bbox: [116.53, 39.61, 116.95, 40.04], childrenNum: 0, parentAdcode: '110000' },
    { adcode: '110115', name: '大兴区', level: 'district', center: [116.341, 39.727], bbox: [116.22, 39.44, 116.72, 39.84], childrenNum: 0, parentAdcode: '110000' },
  ],
  '310000': [
    { adcode: '310101', name: '黄浦区', level: 'district', center: [121.484, 31.232], bbox: [121.45, 31.19, 121.51, 31.25], childrenNum: 0, parentAdcode: '310000' },
    { adcode: '310104', name: '徐汇区', level: 'district', center: [121.437, 31.188], bbox: [121.39, 31.1, 121.47, 31.22], childrenNum: 0, parentAdcode: '310000' },
    { adcode: '310106', name: '静安区', level: 'district', center: [121.448, 31.229], bbox: [121.41, 31.21, 121.48, 31.32], childrenNum: 0, parentAdcode: '310000' },
    { adcode: '310115', name: '浦东新区', level: 'district', center: [121.567, 31.246], bbox: [121.46, 30.84, 121.97, 31.42], childrenNum: 0, parentAdcode: '310000' },
  ],
  '440000': [
    { adcode: '440100', name: '广州市', level: 'city', center: [113.281, 23.125], bbox: [112.95, 22.55, 114.06, 23.94], childrenNum: 11, parentAdcode: '440000' },
    { adcode: '440300', name: '深圳市', level: 'city', center: [114.086, 22.547], bbox: [113.75, 22.44, 114.62, 22.86], childrenNum: 9, parentAdcode: '440000' },
    { adcode: '440400', name: '珠海市', level: 'city', center: [113.554, 22.225], bbox: [113.06, 21.8, 114.32, 22.45], childrenNum: 3, parentAdcode: '440000' },
    { adcode: '440600', name: '佛山市', level: 'city', center: [113.123, 23.029], bbox: [112.38, 22.63, 113.38, 23.58], childrenNum: 5, parentAdcode: '440000' },
    { adcode: '441900', name: '东莞市', level: 'city', center: [113.746, 23.046], bbox: [113.52, 22.65, 114.26, 23.16], childrenNum: 0, parentAdcode: '440000' },
  ],
  '440100': [
    { adcode: '440106', name: '天河区', level: 'district', center: [113.361, 23.125], bbox: [113.3, 23.1, 113.44, 23.23], childrenNum: 0, parentAdcode: '440100' },
    { adcode: '440104', name: '越秀区', level: 'district', center: [113.267, 23.129], bbox: [113.24, 23.11, 113.31, 23.16], childrenNum: 0, parentAdcode: '440100' },
    { adcode: '440115', name: '南沙区', level: 'district', center: [113.537, 22.794], bbox: [113.29, 22.55, 113.72, 22.92], childrenNum: 0, parentAdcode: '440100' },
  ],
  '440300': [
    { adcode: '440304', name: '福田区', level: 'district', center: [114.051, 22.541], bbox: [113.99, 22.5, 114.1, 22.59], childrenNum: 0, parentAdcode: '440300' },
    { adcode: '440305', name: '南山区', level: 'district', center: [113.93, 22.533], bbox: [113.84, 22.45, 114.02, 22.64], childrenNum: 0, parentAdcode: '440300' },
    { adcode: '440306', name: '宝安区', level: 'district', center: [113.883, 22.554], bbox: [113.76, 22.52, 113.98, 22.84], childrenNum: 0, parentAdcode: '440300' },
    { adcode: '440307', name: '龙岗区', level: 'district', center: [114.248, 22.721], bbox: [114.05, 22.58, 114.36, 22.82], childrenNum: 0, parentAdcode: '440300' },
  ],
  '330000': [
    { adcode: '330100', name: '杭州市', level: 'city', center: [120.154, 30.287], bbox: [118.35, 29.19, 120.72, 30.56], childrenNum: 13, parentAdcode: '330000' },
    { adcode: '330200', name: '宁波市', level: 'city', center: [121.55, 29.868], bbox: [120.92, 29.06, 122.27, 30.33], childrenNum: 10, parentAdcode: '330000' },
    { adcode: '330300', name: '温州市', level: 'city', center: [120.672, 28.001], bbox: [119.62, 27.05, 121.27, 28.62], childrenNum: 12, parentAdcode: '330000' },
  ],
  '330100': [
    { adcode: '330106', name: '西湖区', level: 'district', center: [120.13, 30.259], bbox: [120.02, 30.11, 120.17, 30.35], childrenNum: 0, parentAdcode: '330100' },
    { adcode: '330110', name: '余杭区', level: 'district', center: [119.978, 30.273], bbox: [119.67, 30.16, 120.14, 30.52], childrenNum: 0, parentAdcode: '330100' },
    { adcode: '330108', name: '滨江区', level: 'district', center: [120.212, 30.208], bbox: [120.13, 30.15, 120.24, 30.23], childrenNum: 0, parentAdcode: '330100' },
  ],
  '320000': [
    { adcode: '320100', name: '南京市', level: 'city', center: [118.767, 32.042], bbox: [118.35, 31.23, 119.24, 32.61], childrenNum: 11, parentAdcode: '320000' },
    { adcode: '320500', name: '苏州市', level: 'city', center: [120.619, 31.299], bbox: [119.92, 30.76, 121.34, 32.03], childrenNum: 9, parentAdcode: '320000' },
    { adcode: '320200', name: '无锡市', level: 'city', center: [120.302, 31.575], bbox: [119.51, 31.12, 120.61, 31.99], childrenNum: 7, parentAdcode: '320000' },
  ],
  '510000': [
    { adcode: '510100', name: '成都市', level: 'city', center: [104.066, 30.659], bbox: [102.99, 30.09, 104.89, 31.44], childrenNum: 20, parentAdcode: '510000' },
    { adcode: '510700', name: '绵阳市', level: 'city', center: [104.742, 31.464], bbox: [103.75, 30.71, 105.72, 33.03], childrenNum: 9, parentAdcode: '510000' },
  ],
  '510100': [
    { adcode: '510107', name: '武侯区', level: 'district', center: [104.043, 30.642], bbox: [103.95, 30.57, 104.09, 30.67], childrenNum: 0, parentAdcode: '510100' },
    { adcode: '510104', name: '锦江区', level: 'district', center: [104.083, 30.656], bbox: [104.06, 30.56, 104.16, 30.67], childrenNum: 0, parentAdcode: '510100' },
  ],
  '420000': [
    { adcode: '420100', name: '武汉市', level: 'city', center: [114.299, 30.584], bbox: [113.7, 29.97, 115.08, 31.36], childrenNum: 13, parentAdcode: '420000' },
  ],
  '610000': [
    { adcode: '610100', name: '西安市', level: 'city', center: [108.948, 34.263], bbox: [107.67, 33.65, 109.82, 34.74], childrenNum: 13, parentAdcode: '610000' },
  ],
  '500000': [
    { adcode: '500103', name: '渝中区', level: 'district', center: [106.569, 29.553], bbox: [106.5, 29.53, 106.59, 29.58], childrenNum: 0, parentAdcode: '500000' },
    { adcode: '500112', name: '渝北区', level: 'district', center: [106.631, 29.718], bbox: [106.45, 29.57, 106.95, 30.12], childrenNum: 0, parentAdcode: '500000' },
  ],
}

export function allFallbackRegions(): RegionItem[] {
  const seen = new Set<string>()
  const out: RegionItem[] = []
  const push = (item: RegionItem) => {
    if (!seen.has(item.adcode)) {
      seen.add(item.adcode)
      out.push(item)
    }
  }
  push(GLOBAL_REGION)
  push(CHINA_REGION)
  for (const list of Object.values(CHINA_CHILDREN_FALLBACK)) {
    for (const item of list) push(item)
  }
  return out
}

export function buildGlobalAreaSpec(): AreaSpec {
  return {
    geometry: {
      polygons: [
        [
          [
            [-180, -85.0511],
            [0, -85.0511],
            [180, -85.0511],
            [180, 85.0511],
            [0, 85.0511],
            [-180, 85.0511],
            [-180, -85.0511],
          ],
        ],
      ],
    },
    datum: 'WGS84',
    bufferTiles: 0,
    label: '全球范围',
  }
}

export function buildBboxAreaSpec(item: RegionItem, suffix = ''): AreaSpec {
  if (item.adcode === 'global') {
    return buildGlobalAreaSpec()
  }
  const [w, s, e, n] = item.bbox
  return {
    geometry: {
      polygons: [
        [
          [
            [w, s],
            [e, s],
            [e, n],
            [w, n],
            [w, s],
          ],
        ],
      ],
    },
    datum: 'GCJ02',
    bufferTiles: 0,
    label: suffix ? `${item.name}${suffix}` : item.name,
  }
}
