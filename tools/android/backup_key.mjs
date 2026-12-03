import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
export function encryptBackup(material,recipient,pin){
 const publicKey=crypto.createPublicKey(recipient);
 if(publicKey.asymmetricKeyType!=='rsa'||publicKey.asymmetricKeyDetails.modulusLength<4096)throw Error('Backup requires a 4096-bit RSA recipient');
 const format='couchjet-keystore-backup-v1',key=crypto.randomBytes(32),nonce=crypto.randomBytes(12),plaintext=Buffer.from(JSON.stringify(material));
 try{
  const cipher=crypto.createCipheriv('aes-256-gcm',key,nonce);cipher.setAAD(Buffer.from(format+':'+pin));
  const ciphertext=Buffer.concat([cipher.update(plaintext),cipher.final()]);
  return {format,certificate_sha256:pin,recipient_sha256:crypto.createHash('sha256').update(publicKey.export({type:'spki',format:'der'})).digest('hex'),wrapped_key:crypto.publicEncrypt({key:publicKey,oaepHash:'sha256',padding:crypto.constants.RSA_PKCS1_OAEP_PADDING},key).toString('base64'),nonce:nonce.toString('base64'),tag:cipher.getAuthTag().toString('base64'),ciphertext:ciphertext.toString('base64')};
 }finally{key.fill(0);plaintext.fill(0);}
}
if(process.argv[1]&&pathToFileURL(path.resolve(process.argv[1])).href===import.meta.url){
 const names=['ANDROID_KEYSTORE_BASE64','COUCHJET_KEYSTORE_PASSWORD','COUCHJET_KEY_ALIAS','COUCHJET_KEY_PASSWORD'];
 for(const name of names)if(!process.env[name])throw Error('Missing required existing signing material: '+name);
 const material=Object.fromEntries(names.map(name=>[name,process.env[name]]));
 const recipient=Buffer.from(process.env.BACKUP_RECIPIENT_BASE64||'','base64').toString('utf8');
 const pin=fs.readFileSync('apps/android/release-cert.sha256','utf8').trim();
 const encrypted=encryptBackup(material,recipient,pin);
 fs.writeFileSync(path.join(process.env.RUNNER_TEMP,'couchjet-keystore-backup.enc.json'),JSON.stringify(encrypted,null,2)+'\n',{mode:0o600});
 console.log('Encrypted existing-key backup created; no rotation. Recipient SHA-256: '+encrypted.recipient_sha256);
}
