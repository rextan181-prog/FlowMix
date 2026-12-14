/** @type {import('tailwindcss').Config} */
export default {
  content: ["./index.html", "./src/**/*.{js,ts,jsx,tsx}"],
  theme: {
    extend: {
      colors: {
        studio: {
          bg: "#090B0E",
          strip: "#11151B",
          active: "#171C24",
          border: "#222A35",
          accent: "#38BDF8",
          warn: "#F59E0B",
          danger: "#EF4444",
          green: "#22C55E",
          yellow: "#EAB308",
          text: "#E6EDF3",
          muted: "#8B949E",
          dim: "#525C69",
        },
      },
      fontFamily: {
        sans: ['"Inter"', "Segoe UI", "system-ui", "sans-serif"],
        mono: ['"JetBrains Mono"', "Cascadia Mono", "Consolas", "monospace"],
      },
      borderRadius: {
        DEFAULT: "4px",
        sm: "2px",
        md: "4px",
        lg: "4px",
      },
    },
  },
  plugins: [],
};
