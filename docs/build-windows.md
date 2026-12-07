# Compiler Veloquin sous Windows

Guide pour Windows 10 (1809 ou plus récent) ou Windows 11, en `x86_64`.
Veloquin embarque Servo, qui demande une chaîne d'outils C++ en plus de Rust.
Le premier build est long (de 30 minutes à plus d'une heure selon le PC) ;
les suivants ne recompilent que le code de Veloquin.

Le moteur de secours (WebView2, voir [webview.md](webview.md)) ne demande
rien de plus pour compiler. Pour s'en servir, il faut le runtime WebView2,
déjà présent dans Windows 11 et les Windows 10 à jour ; sans lui, l'icône
« moteur » n'apparaît pas.

Inutile d'installer MozillaBuild ou GStreamer : le moteur JavaScript
(SpiderMonkey) est téléchargé précompilé pendant le build, et Veloquin
n'active pas la lecture audio/vidéo GStreamer.

## 1. Installer les outils (une seule fois)

Ouvrir **PowerShell** (pas besoin d'être administrateur sauf mention).

### Visual Studio Build Tools 2022

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--passive --wait --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.VC.ATL --add Microsoft.VisualStudio.Component.Windows11SDK.26100"
```

Composants requis (à cocher à la main dans « Visual Studio Installer » si on
préfère l'interface) :

- MSVC v143, outils de build C++ x64/x86 (dernière version)
- C++ ATL pour les derniers outils de build v143 (x86 et x64)
- SDK Windows 10 ou 11, version 10.0.19041.0 ou plus récente

Garder **une seule** version de Visual Studio installée évite des erreurs de
détection.

### Rust, LLVM, CMake, Ninja, uv, Git

```powershell
winget install --id Rustlang.Rustup -e
winget install --id LLVM.LLVM -e
winget install --id Kitware.CMake -e
winget install --id Ninja-build.Ninja -e
winget install --id astral-sh.uv -e
winget install --id Git.Git -e
```

- **LLVM** fournit `clang-cl` et `libclang`, utilisés par les bindings C++ de
  Servo. winget ne l'ajoute pas au `PATH` :

  ```powershell
  [Environment]::SetEnvironmentVariable("Path", [Environment]::GetEnvironmentVariable("Path", "User") + ";C:\Program Files\LLVM\bin", "User")
  [Environment]::SetEnvironmentVariable("LIBCLANG_PATH", "C:\Program Files\LLVM\bin", "User")
  ```

- **uv** fournit Python, utilisé par Servo pour générer ses bindings WebIDL.
  Un Python 3.11 ou plus récent dans le `PATH` marche aussi.

**Fermer puis rouvrir PowerShell** pour que le nouveau `PATH` soit pris en
compte.

### Chemins longs

Servo a des chemins de fichiers très longs. Dans un PowerShell
**administrateur** :

```powershell
New-ItemProperty -Path "HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem" -Name "LongPathsEnabled" -Value 1 -PropertyType DWORD -Force
git config --global core.longpaths true
```

Et cloner le dépôt dans un dossier court, par exemple `C:\dev`.

### Vérifier

```powershell
rustup --version
clang --version
cmake --version
ninja --version
uv --version
```

Les cinq commandes doivent répondre. La bonne version de Rust (figée dans
`rust-toolchain.toml`) est installée automatiquement au premier `cargo`.

## 2. Récupérer et compiler

```powershell
mkdir C:\dev -Force
cd C:\dev
git clone https://github.com/ChatCarbo/Veloquin.git veloquin
cd veloquin
cargo build --release
```

Le binaire est produit dans `target\release\veloquin.exe`.

Pour un build de développement (compilation plus rapide de Veloquin, Servo
reste optimisé) : `cargo build`, binaire dans `target\debug\veloquin.exe`.

## 3. Lancer

```powershell
.\target\release\veloquin.exe
.\target\release\veloquin.exe servo.org
.\target\release\veloquin.exe "navigateur rust"
```

Sans argument, Veloquin ouvre DuckDuckGo. Un argument qui ressemble à une
adresse est ouvert en `https://`, sinon il part en recherche DuckDuckGo.

Journal détaillé (utile pour un rapport de bug) :

```powershell
$env:RUST_LOG = "info"; .\target\debug\veloquin.exe
```

En release, Veloquin n'ouvre pas de console : lancer la version debug pour
voir les messages.

## 4. Sans compiler : le binaire de la CI

Chaque pull request lance un build Windows sur GitHub Actions. Le binaire
`veloquin.exe` est téléchargeable 14 jours dans l'onglet **Actions** du dépôt,
ouvrir le run puis la section **Artifacts**, `veloquin-windows-x86_64`.

## Icône de l'exécutable

`veloquin.exe` embarque l'icône `assets/veloquin.ico` (16 à 256 px), lue
par `crates/app/build.rs` avec la crate `winresource` ; la fenêtre et la
barre des tâches la relisent au démarrage. Elle est générée depuis
`assets/veloquin.svg`. Pour la refaire après un changement du logo (Linux,
`librsvg2-bin` et ImageMagick) :

```sh
for s in 16 20 24 32 40 48 64 128 256; do
  rsvg-convert -w $s -h $s assets/veloquin.svg -o /tmp/$s.png
done
convert /tmp/{16,20,24,32,40,48,64,128,256}.png assets/veloquin.ico
```

## Problèmes connus

| Symptôme | Solution |
| :--- | :--- |
| `Unable to find libclang` ou `clang-cl` introuvable | `LIBCLANG_PATH` et le `PATH` vers `C:\Program Files\LLVM\bin` (voir plus haut), puis rouvrir PowerShell. |
| libclang « 32 bits » ou erreur d'architecture | `rustup set default-host x86_64-pc-windows-msvc` |
| `api-ms-win-crt-runtime-l1-1-0.dll` manquant | Définir `WindowsSdkDir` sur `C:\Program Files (x86)\Windows Kits\10`. |
| Erreurs de chemin trop long, fichiers introuvables | Activer les chemins longs (ci-dessus) et compiler depuis `C:\dev\veloquin`. |
| Erreurs d'édition de liens après une mise à jour | Mettre à jour Visual Studio Build Tools depuis « Visual Studio Installer ». |
| `MozTools or MozillaBuild not found` | Le téléchargement de SpiderMonkey précompilé a échoué (réseau, proxy). Relancer le build ; vérifier que `curl --version` répond. |
| `uv not found - Falling back to the default python` | Simple avertissement si un Python 3.11+ est présent. Sinon installer uv. |
| Fenêtre noire ou plantage au démarrage | Mettre à jour le pilote graphique. Servo utilise OpenGL (WGL) sous Windows. Lancer la version debug avec `RUST_LOG=info` et joindre la sortie. |

Source pour les prérequis : [guide de build Windows de Servo](https://book.servo.org/building/windows.html)
et le `winget.json` du bootstrap de Servo (CMake, LLVM, Ninja).
