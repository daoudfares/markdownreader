# Markdown Reader

Lecteur de bureau pour les fichiers Markdown (`.md`), Mermaid (`.mmd`) et D2 (`.d2`).
Mode nuit par défaut, rechargement automatique quand le fichier change.

## Prérequis

- [Rust](https://rustup.rs) (stable)
- Windows 10 ou 11 avec WebView2 Runtime (inclus dans Windows 11)

## Compiler

```
cargo build --release
```

L'exécutable est créé dans `target/release/markdownreader.exe`. Il est autonome :
Mermaid, D2 et highlight.js sont embarqués, aucune connexion n'est nécessaire.

## Lancer

```
cargo run --release -- samples/demo.md
```

Sans argument, l'application démarre sur un écran d'accueil : bouton « Ouvrir »,
`Ctrl+O` ou glisser-déposer d'un fichier.

## Installer

Il n'y a pas d'installeur : l'exécutable est autonome.

Avec Rust, depuis le dépôt :

```
cargo install --path .
```

La commande `markdownreader` est alors disponible partout :
`markdownreader mon-fichier.md`.

Sans Rust, copier `markdownreader.exe` dans un dossier fixe (par exemple
`%LOCALAPPDATA%\Programs\MarkdownReader\`) et créer un raccourci.

Pour ouvrir les fichiers par double-clic : clic droit sur un fichier `.md`,
« Ouvrir avec », « Choisir une autre application », sélectionner l'exécutable,
puis « Toujours ». Répéter pour `.mmd` et `.d2`.

## Tests

```
cargo test
```

## Linux

Le code prévoit Linux mais n'y a jamais été compilé ni testé. Paquets attendus
sur Debian/Ubuntu :

```
sudo apt install build-essential pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev libdbus-1-dev
```

## Licences tierces

Les bibliothèques embarquées dans `assets/vendor/` gardent leur licence,
fournie dans `assets/vendor/licenses/` : Mermaid (MIT), D2 (MPL-2.0),
highlight.js (BSD-3-Clause).
