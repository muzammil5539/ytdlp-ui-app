// Prints the config overlay that turns the updater on: node updater-config.js <public key> <owner/repo>
const [pubkey, repo] = process.argv.slice(2);
if (!pubkey || !repo) { console.error('usage: updater-config.js <public key> <owner/repo>'); process.exit(1); }
console.log(JSON.stringify({
  bundle: { createUpdaterArtifacts: true },
  plugins: { updater: { pubkey, endpoints: [`https://github.com/${repo}/releases/latest/download/latest.json`] } },
}, null, 2));
