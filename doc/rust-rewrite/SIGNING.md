# Netclip Authenticode 签名

默认打包生成未签名程序，并在 netclip-signing.json 中标记。签名发布需要 Windows SDK 的 SignTool、具有 Code Signing EKU 的有效证书及可访问的私钥。脚本不创建证书或修改信任库。

## 正式签名

在项目根目录运行，替换指纹和时间戳地址为证书供应方提供的值。

```powershell
.\rust\scripts\package-portable.ps1 -OutputDirectory .\dist-rust\netclip-signed -SigningThumbprint '证书的40位指纹' -SigningStore CurrentUser -TimestampUrl 'https://你的RFC3161服务地址'
.\rust\scripts\archive-portable.ps1 -PackageDirectory .\dist-rust\netclip-signed -ArchivePath .\dist-rust\netclip-signed.zip
```

可用 -SigningStore LocalMachine 选择本机 My 库，运行账户必须有私钥访问权限。可用 -SignToolPath 指定 signtool.exe。脚本对两个 EXE 使用 SHA256 签名并请求 RFC 3161 SHA256 时间戳，随后按 Windows Authenticode 策略验证。失败时不发布该包。归档时重新核对 EXE 哈希和签名状态，并输出 ZIP 的 SHA256 文件。签名清单和哈希应通过可信渠道核对。

## 仅限个人电脑的自签名

自签名证书默认不受其他电脑信任。签名可以标识签署者和检测文件改动，无法保证卡巴斯基或其他安全软件放行。请先确认自己接受证书信任范围内其他签名程序的风险。建议仅使用当前用户证书库，并保护私钥。

如决定自行创建证书，可在 PowerShell 中运行以下命令。此步骤需要你主动执行。

```powershell
$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Netclip Personal Signing' -CertStoreLocation Cert:\CurrentUser\My -KeyExportPolicy NonExportable -HashAlgorithm SHA256
Export-Certificate -Cert $cert -FilePath .\netclip-personal-signing.cer
$cert | Select-Object Subject, Thumbprint, NotAfter
```

CER 仅包含公钥。核对证书指纹后，如确实希望当前用户信任此证书，可手动导入当前用户 Root 和 TrustedPublisher。不要从不可信来源导入证书，不要复制私钥。其他电脑需要独立核验并明确决定是否信任公钥。

```powershell
Import-Certificate -FilePath .\netclip-personal-signing.cer -CertStoreLocation Cert:\CurrentUser\Root
Import-Certificate -FilePath .\netclip-personal-signing.cer -CertStoreLocation Cert:\CurrentUser\TrustedPublisher
.\rust\scripts\package-portable.ps1 -OutputDirectory .\dist-rust\netclip-personal -SigningThumbprint $cert.Thumbprint -LocalSelfSigned
```

个人模式允许省略时间戳。证书过期后无时间戳签名可能无法验证。个人模式仍要求 Windows 验证成功，未建立信任会失败。使用完毕后，可在证书管理器的当前用户受信任的根证书颁发机构和受信任的发布者中按指纹删除该证书。删除个人库中的证书及私钥前确认不再需要签名，删除后可能无法恢复。

微软文档 https://learn.microsoft.com/en-us/windows/win32/seccrypto/using-signtool-to-sign-a-file
