param([Parameter(Mandatory=$true)][string]$Backup,[Parameter(Mandatory=$true)][string]$RecoveryKey,[string]$Destination='')
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -TypeDefinition @"
using System;using System.IO;using System.Text;using System.Text.Json;using System.Security.Cryptography;
public static class CouchjetRestore {
 public static string Step="initialization";
 static int Int32(BinaryReader r){var b=r.ReadBytes(4);if(b.Length!=4)throw new Exception();Array.Reverse(b);return BitConverter.ToInt32(b,0);}
 static void Utf(BinaryReader r){var b=r.ReadBytes(2);int n=(b[0]<<8)|b[1];r.ReadBytes(n);}
 static bool CertificateMatches(byte[] store,string expected){
  using(var r=new BinaryReader(new MemoryStream(store))){
   if(unchecked((uint)Int32(r))!=0xFEEDFEED)throw new Exception();int version=Int32(r),count=Int32(r);
   for(int i=0;i<count;i++){int kind=Int32(r);Utf(r);r.ReadBytes(8);int chain=1;
    if(kind==1){r.ReadBytes(Int32(r));chain=Int32(r);}else if(kind!=2)throw new Exception();
    for(int c=0;c<chain;c++){if(version==2)Utf(r);byte[] cert=r.ReadBytes(Int32(r));if(Convert.ToHexString(SHA256.HashData(cert)).ToLowerInvariant()==expected)return true;}
   }return false;
  }
 }
 public static void Run(string pass,string backup,string recovery,string destination){
  const string pin="e59c399599c2109a48984ba66b1b1b0d5cf9c43bf44ada8533b6837c747e3cc6";
  using(var rsa=RSA.Create())using(var envelope=JsonDocument.Parse(File.ReadAllText(backup))){
   Step="local encrypted recovery key";
   rsa.ImportFromEncryptedPem(File.ReadAllText(recovery),pass);var e=envelope.RootElement;
   if(e.GetProperty("format").GetString()!="couchjet-keystore-backup-v1"||e.GetProperty("certificate_sha256").GetString()!=pin)throw new Exception();
   string recipient=Convert.ToHexString(SHA256.HashData(rsa.ExportSubjectPublicKeyInfo())).ToLowerInvariant();if(recipient!=e.GetProperty("recipient_sha256").GetString())throw new Exception();
   Step="RSA envelope";
   byte[] key=rsa.Decrypt(Convert.FromBase64String(e.GetProperty("wrapped_key").GetString()),RSAEncryptionPadding.OaepSHA256);
   byte[] ciphertext=Convert.FromBase64String(e.GetProperty("ciphertext").GetString()),clear=new byte[ciphertext.Length];
   try{
    Step="AES-GCM authentication";
    using(var aes=new AesGcm(key,16)){aes.Decrypt(Convert.FromBase64String(e.GetProperty("nonce").GetString()),ciphertext,Convert.FromBase64String(e.GetProperty("tag").GetString()),clear,Encoding.UTF8.GetBytes("couchjet-keystore-backup-v1:"+pin));}
    using(var payload=JsonDocument.Parse(clear)){
     byte[] store=Convert.FromBase64String(payload.RootElement.GetProperty("ANDROID_KEYSTORE_BASE64").GetString());
     try{
      Step="existing JKS certificate";
      if(!CertificateMatches(store,pin))throw new Exception();
      foreach(var name in new[]{"COUCHJET_KEYSTORE_PASSWORD","COUCHJET_KEY_ALIAS","COUCHJET_KEY_PASSWORD"})if(String.IsNullOrEmpty(payload.RootElement.GetProperty(name).GetString()))throw new Exception();
      if(!String.IsNullOrEmpty(destination)){
       string full=Path.GetFullPath(destination);for(var dir=new DirectoryInfo(full);dir!=null;dir=dir.Parent){if(Directory.Exists(Path.Combine(dir.FullName,".git"))||File.Exists(Path.Combine(dir.FullName,".git")))throw new Exception("Refusing plaintext inside git checkout");}
       Directory.CreateDirectory(full);string jks=Path.Combine(full,"couchjet-existing-release.jks"),credentials=Path.Combine(full,"signing-credentials.private.json");if(File.Exists(jks)||File.Exists(credentials))throw new Exception("Refusing overwrite");
       File.WriteAllBytes(jks,store);File.WriteAllBytes(credentials,clear);
      }
     }finally{Array.Clear(store);}
    }
   }finally{Array.Clear(key);Array.Clear(clear);}
  }
 }
}
"@
$backupPath=(Resolve-Path -LiteralPath $Backup).Path
$keyPath=(Resolve-Path -LiteralPath $RecoveryKey).Path
$form=New-Object Windows.Forms.Form
$form.Text='Couchjet: Backup lokal prüfen'
$form.Size=New-Object Drawing.Size(520,235)
$form.StartPosition='CenterScreen'
$form.TopMost=$true
$label=New-Object Windows.Forms.Label
$label.Text='Backup-Passwort nur lokal eingeben. Ohne -Destination wird ausschließlich im Speicher geprüft: Entschlüsselung, Zertifikat und enthaltene Zugangsdaten. Es wird kein Klartextschlüssel gespeichert.'
$label.Location=New-Object Drawing.Point(18,16)
$label.Size=New-Object Drawing.Size(475,65)
$form.Controls.Add($label)
$backupPasswordBox=New-Object Windows.Forms.TextBox
$backupPasswordBox.UseSystemPasswordChar=$true
$backupPasswordBox.Location=New-Object Drawing.Point(18,90)
$backupPasswordBox.Width=470
$form.Controls.Add($backupPasswordBox)
$button=New-Object Windows.Forms.Button
$button.Text='Backup prüfen'
$button.Location=New-Object Drawing.Point(18,135)
$button.Size=New-Object Drawing.Size(300,32)
$button.Add_Click({
 try {
  [CouchjetRestore]::Run($backupPasswordBox.Text,$backupPath,$keyPath,$Destination)
  $backupPasswordBox.Clear();Write-Output 'BACKUP_VERIFIED: authentication, recipient, existing JKS certificate and credentials; no secret output.'
  if(-not $Destination){Set-Content -LiteralPath (Join-Path (Split-Path $backupPath) 'Couchjet-Backup-Pruefung.txt') -Value 'Lokale Entschlüsselung erfolgreich. RSA-Empfänger, AES-GCM-Authentifizierung, bestehendes JKS-Zertifikat und vorhandene Zugangsdaten geprüft. Kein Klartextschlüssel geschrieben.'}
  $form.Close()
 } catch {[Windows.Forms.MessageBox]::Show(('Prüfung fehlgeschlagen bei: '+[CouchjetRestore]::Step+'. Es werden keine privaten Details angezeigt.'))|Out-Null}
})
$form.Controls.Add($button)
$form.AcceptButton=$button
[void]$form.ShowDialog()
