// Prints the updater's latest.json: node latest-json.js <folder of installers> <owner/repo> <tag>
const fs = require('fs'), path = require('path');
const [dir, repo, tag] = process.argv.slice(2);
const platforms = {};
for (const [platform, ending] of [['linux-x86_64', '.AppImage'], ['windows-x86_64', '-setup.exe']]) {
  const name = fs.readdirSync(dir).find(f => f.endsWith(ending));
  if (!name) { console.error(`no ${ending} in ${dir}`); process.exit(1); }
  platforms[platform] = {
    signature: fs.readFileSync(path.join(dir, name + '.sig'), 'utf8').trim(),
    url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(name)}`,
  };
}
console.log(JSON.stringify({ version: tag.replace(/^v/, ''), pub_date: new Date().toISOString(), platforms }, null, 2));
