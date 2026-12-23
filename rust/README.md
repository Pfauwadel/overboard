# Overboard en Rust

Portage complet d'Overboard en Rust, sans .NET ni Avalonia : un seul exécutable, mêmes fonctions, mêmes raccourcis
(voir le [README principal](../README.md)). Les deux versions partagent le format `.overboard`, les préférences et le dossier
de données : on passe de l'une à l'autre sans rien convertir. Sous Windows, elles ne tournent pas en même temps
sur les mêmes données : la seconde lancée passe la main à la première.

## Construire

[Rust](https://rustup.rs) 1.89 ou plus récent.

```sh
cargo run --release      # lancer
cargo test               # vérifier
cargo run --release --example tour -- apercu.png   # dessiner un tableau d'exemple, sans fenêtre
```

L'exécutable est `target/release/overboard` (`overboard.exe` sous Windows).
Depuis Linux, pour Windows : `rustup target add x86_64-pc-windows-gnu`, le paquet `mingw-w64`,
puis `cargo build --release --target x86_64-pc-windows-gnu`.

Sous Linux, il faut `libxkbcommon-x11` et `libX11-xcb`, présentes sur la plupart des bureaux, ainsi qu'un
portail (`xdg-desktop-portal`) ou `zenity` pour choisir des fichiers.

## Différences avec la version .NET

- `Ctrl+N` crée bien un nouveau tableau (le raccourci était annoncé mais absent).
- Le raccourci global n'utilise plus `libuiohook` (LGPL) : crochets Windows, *event tap* macOS et réservation des touches
  sous X11 sont appelés directement.
- Sous X11, la capture d'écran ne dépend plus d'ImageMagick.
- Les fenêtres du mode dessin n'existent que pendant le dessin.
- La pression du stylet n'est prise en compte que sous Windows. Ailleurs, le trait garde une largeur constante, comme à la souris.

## État des plateformes

- **Linux (X11)** : essayé, dessin, tableau, presse-papiers, raccourcis et boutons globaux, menu.
- **Windows** : essayé sous Wine seulement.
- **macOS** : le code compile, mais n'a jamais été lancé.

## Structure

- `src/ink/` : moteur de dessin (outils, lissage, formes, texte, sélection, annuler/rétablir)
- `src/paint.rs`, `src/text.rs`, `src/geom.rs` : dessin par le processeur ([tiny-skia](https://github.com/linebender/tiny-skia)),
  mise en page du texte ([cosmic-text](https://github.com/pop-os/cosmic-text)), géométrie
- `src/ui/` : barre d'outils, bandeau d'aide, questions, et la vue qui assemble tout en ne redessinant que ce qui change
- `src/window/` : fenêtres ([winit](https://github.com/rust-windowing/winit)) et affichage, par système
- `src/overlay.rs`, `src/screen.rs` : mode dessin, une fenêtre transparente par écran ; capture d'écran
- `src/board/` : fenêtre du tableau, format `.overboard`, sauvegarde automatique
- `src/input/` : raccourci et boutons de souris globaux, par système
- `src/tray.rs`, `src/app.rs` : icône et menu de la zone de notification ; l'application
- `src/distribution/` : instance unique, association des fichiers, lancement avec la session, recherche de nouvelle version

Seules les bibliothèques sous licences permissives sont utilisées ; `cargo tree` les liste.
