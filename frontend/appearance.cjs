// Existing utilities use the same ramp for ink and paper. Keep their light
// values, but separate the roles at night (including hover, focus and /alpha).
const neutrals = ['gray', 'slate', 'stone', 'neutral', 'zinc', 'blue', 'indigo', 'purple', 'violet'];
const statuses = ['red', 'rose', 'orange', 'amber', 'yellow', 'lime', 'green', 'emerald', 'teal', 'cyan', 'sky', 'pink'];
const dark = {};
function channels(hex) {
  return hex.slice(1).match(/../g).map(pair => parseInt(pair, 16)).join(' ');
}
function themed(token, light, night) {
  dark['--' + token] = channels(night);
  return 'rgb(var(--' + token + ', ' + channels(light) + ') / <alpha-value>)';
}

const surface = { 50:'#171b22', 100:'#292f39', 200:'#343c48', 300:'#434e5f', 400:'#515f76', 500:'#526178', 600:'#506179', 700:'#52637c', 800:'#485970', 900:'#40516a', 950:'#344761' };
const ink = { 300:'#a6b0bf', 400:'#aeb8c7', 500:'#bcc5d2', 600:'#cbd2dc', 700:'#d8dce3', 800:'#e4e6eb', 900:'#f0eee6', 950:'#fffdf8' };

function palette(role, ramp) {
  return ({ theme }) => {
    const colors = theme('colors');
    const result = {};
    if (role === 'surface') result.white = themed('sheet', '#ffffff', '#202631');
    for (const family of neutrals) {
      result[family] = Object.fromEntries(Object.entries(ramp).map(([shade, night]) =>
        [shade, themed(role + '-' + shade, colors[family][shade], night)]));
    }
    for (const family of statuses) {
      const colorsForStatus = colors[family];
      const shades = role === 'ink' ? [400,500,600,700,800,900,950] : [50,100,200,300];
      result[family] = Object.fromEntries(shades.map(shade => {
        const nightShade = role === 'ink' ? (shade >= 800 ? 200 : 300) : (shade <= 100 ? 950 : 800);
        return [shade, themed(family + '-' + shade, colorsForStatus[shade], colorsForStatus[nightShade])];
      }));
    }
    return result;
  };
}

module.exports = {
  extend: {
    backgroundColor: palette('surface', surface),
    textColor: palette('ink', ink),
    borderColor: palette('line', { 50:'#303846', 100:'#343e4d', 200:'#424c5d', 300:'#596577', 900:'#7488a6' }),
  },
  plugin: ({ addBase, theme }) => {
    for (const key of ['backgroundColor', 'textColor', 'borderColor']) theme(key);
    addBase({ 'html.dark': dark });
  },
};
