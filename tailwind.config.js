/** @type {import('tailwindcss').Config} */
export default {
  content: [
    "./index.html",
    "./src/**/*.{vue,js,ts,jsx,tsx}",
  ],
  darkMode: 'class',
  theme: {
    extend: {
      colors: {
        bili: {
          pink: '#B9A2FA', // 播放器主色
          hot: '#B9A2FA',  // 当前导航和交互高亮
          accent: '#AD93F8',
        },
        surface: {
          DEFAULT: '#0d0d13',
          subtle: '#121219',
          panel: '#1f1f2a',
          border: '#32323e',
          hover: '#2a2a36',
        }
      },
      fontFamily: {
        sans: [
          'PingFang SC',
          'Hiragino Sans GB',
          'Microsoft YaHei',
          'Segoe UI',
          'system-ui',
          '-apple-system',
          'sans-serif',
        ],
      },
      boxShadow: {
        'glow': '0 0 24px -4px rgba(182, 155, 249, 0.16)',
        'glow-blue': '0 0 24px -4px rgba(182, 155, 249, 0.18)',
        'modal': '0 20px 40px -15px rgba(0, 0, 0, 0.7)',
      }
    },
  },
  plugins: [],
}
