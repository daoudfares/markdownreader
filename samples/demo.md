# Markdown Reader — démonstration

Ce document montre ce que le lecteur sait afficher : du **Markdown** (avec les
extensions GitHub), des diagrammes [Mermaid](#diagramme-mermaid) et des
diagrammes [D2](#diagramme-d2).

Fichiers de diagramme seuls : [flux.mmd](flux.mmd) et [architecture.d2](architecture.d2).

## Mise en forme

Texte en *italique*, en **gras**, ~~barré~~, du `code en ligne` et un
[lien externe](https://commonmark.org).

> [!NOTE]
> Le mode nuit est le mode par défaut. Le bouton en haut à droite bascule en mode clair.

- [x] Markdown
- [x] Mermaid
- [x] D2
- [ ] Une tâche restante

| Format   | Extensions            | Rendu                |
|----------|-----------------------|----------------------|
| Markdown | `.md`, `.markdown`    | HTML                 |
| Mermaid  | `.mmd`, `.mermaid`    | SVG, zoom et panoramique |
| D2       | `.d2`                 | SVG, zoom et panoramique |

## Code

```rust
/// Détecte le type de document d'après son extension.
fn kind(path: &Path) -> Option<Kind> {
    match path.extension()?.to_str()? {
        "md" | "markdown" => Some(Kind::Markdown),
        "mmd" | "mermaid" => Some(Kind::Mermaid),
        "d2" => Some(Kind::D2),
        _ => None,
    }
}
```

## Diagramme Mermaid

```mermaid
sequenceDiagram
    participant U as Utilisateur
    participant A as Application
    participant F as Fichier
    U->>A: Ouvre demo.md
    A->>F: Lit le contenu
    F-->>A: Markdown
    A-->>U: Affiche le rendu
    F--)A: Le fichier change
    A-->>U: Recharge l'affichage
```

## Diagramme D2

```d2
direction: right
fichier: Fichier .md {shape: page}
rust: Rust {
  parseur: pulldown-cmark
  serveur: Protocole app://
  parseur -> serveur: HTML
}
vue: Vue web {
  mermaid: Mermaid
  d2: D2 (WebAssembly)
}
fichier -> rust.parseur: lecture
rust.serveur -> vue: page
```

## Notes

Une note de bas de page[^1] et une ligne de séparation.

---

[^1]: Les notes sont regroupées en fin de document.
