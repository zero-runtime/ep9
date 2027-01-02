// stress-every: 20
// The certificates of a connection as the classes of node:crypto: X509Certificate with its issuer, KeyObject, and what
// createSecureContext says of a KeyObject.
const tls = require('tls'), fs = require('fs'), path = require('path');
const { X509Certificate, createPrivateKey, createPublicKey, createHash } = require('crypto');
const file = (n) => fs.readFileSync(path.join(__dirname, 'keys', n));
const ca = file('ca.crt'), cert = Buffer.concat([file('rsa.crt'), ca]), key = file('rsa.key');
const say = (name, c) => {
  if (!c) return console.log(name, c);
  console.log(name, c instanceof X509Certificate, c.subject.split('\n').pop(), '|', c.issuer.split('\n').pop(), c.ca, c.serialNumber.length > 8);
};
const server = tls.createServer({ key, cert, ca, requestCert: true, rejectUnauthorized: true }, (s) => {
  const mine = s.getX509Certificate(), peer = s.getPeerX509Certificate();
  say('server, own', mine); say('server, peer', peer);
  console.log(mine.checkPrivateKey(createPrivateKey(key)), mine.raw.equals(s.getCertificate().raw), peer.raw.equals(s.getPeerCertificate().raw));
  let n = 0; for (let c = peer; c && n < 5; c = c.issuerCertificate) n++;
  console.log('server, chain', n);
  s.end();
});
server.listen(0, '127.0.0.1', () => {
  const c = tls.connect({ port: server.address().port, host: '127.0.0.1', servername: 'localhost', ca, key: file('client.key'), cert: file('client.crt') }, () => {
    const peer = c.getPeerX509Certificate(), up = peer.issuerCertificate;
    say('client, peer', peer); say('client, its issuer', up); say('the end', up.issuerCertificate);
    console.log(peer.issuerCertificate === up, peer.checkIssued(up), peer.verify(up.publicKey), peer.checkHost('localhost'), peer.checkHost('other.example'), peer.checkIP('127.0.0.1'));
    console.log(peer.publicKey.type, peer.publicKey.asymmetricKeyType, peer.publicKey.equals(createPublicKey(key)));
    const old = c.getPeerCertificate(true);
    console.log(old.raw.equals(peer.raw), old.fingerprint256 === peer.fingerprint256, old.pubkey.equals(peer.publicKey.export({ type: 'spki', format: 'der' })), JSON.stringify(peer.toLegacyObject().subject) === JSON.stringify(old.subject));
    console.log(createHash('sha512').update(peer.raw).digest('hex').toUpperCase() === peer.fingerprint512.replaceAll(':', ''));
    console.log(tls.checkServerIdentity('localhost', peer.toLegacyObject()), tls.checkServerIdentity('other.example', peer.toLegacyObject()).code);
    say('client, own', c.getX509Certificate());
  });
  c.resume(); c.on('close', () => { server.close(); console.log('closed', c.getPeerX509Certificate(), c.getX509Certificate()); });
});
for (const key of [createPrivateKey(file('rsa.key')), { pem: createPrivateKey(file('rsa.key')) }, [createPrivateKey(file('rsa.key'))]]) {
  try { tls.createSecureContext({ key, cert }); console.log('taken'); } catch (e) { console.log(e.name, e.code, e.message.split('\n')[0].slice(0, 120)); }
}
const made = createPrivateKey(file('rsa.key')).export({ type: 'pkcs8', format: 'pem', cipher: 'aes-256-cbc', passphrase: 'open' });
console.log(typeof tls.createSecureContext({ key: made, passphrase: 'open', cert }).context);
try { tls.createSecureContext({ key: made, passphrase: 'shut', cert }); } catch (e) { console.log(e.name, e.code.startsWith('ERR_OSSL_')); } // (the salt is random: 1 in 256 has a good padding)
