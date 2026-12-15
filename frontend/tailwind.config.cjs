module.exports = {
  darkMode: "class",
  content: ["./frontend/index.html", "./frontend/src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      fontFamily: {
        sans: ["Inter", "ui-sans-serif", "system-ui", "sans-serif"],
      },
      colors: {
        ink: {
          950: "#0b1014",
          900: "#10171d",
          800: "#18232b",
          700: "#26343d",
        },
        jade: {
          300: "#88d7bc",
          400: "#59c3a0",
          500: "#35a982",
          600: "#258765",
        },
      },
      boxShadow: {
        panel: "0 18px 60px -28px rgba(0, 0, 0, .35)",
      },
    },
  },
  plugins: [],
};
