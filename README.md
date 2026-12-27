# Facelogin

Déverrouillage par reconnaissance faciale **infrarouge** pour Ubuntu et GNOME, dans l'esprit de Windows Hello.
*Infrared face unlock for Ubuntu/GNOME. Documentation and interface are in French for now.*

- Écran de verrouillage, écran de connexion et trousseau GNOME
- Les deux yeux doivent être ouverts et la tête tournée vers l'écran
- Animation intégrée sous le champ du mot de passe, application de réglages avec enregistrement guidé
- Plusieurs comptes, chacun avec ses réglages
- Tout reste sur l'ordinateur : aucune image conservée, données chiffrées, service sans accès au réseau
- Le mot de passe fonctionne toujours

> **État : expérimental.** Développé et essayé sur un seul ordinateur (HP EliteBook X Flip G1i, Zorin OS 18). Lisez les limites avant de l'utiliser.

## Limites de sécurité

- **La détection d'imitations est récente et peu éprouvée.** Une photo imprimée du visage enregistré a été refusée à chaque essai, mais sur un seul ordinateur, avec un seul papier. Masques et impressions soignées n'ont pas été essayés. Une vidéo sur téléphone n'a pas été détectée par la caméra infrarouge (5 essais).
- **Seuils réglés sur très peu de personnes et une seule caméra.** Aucun taux de fausse acceptation n'est connu.
- **Un regard en coin**, tête droite, n'est pas détecté.
- **Sans disque chiffré**, une personne ayant l'ordinateur en main peut contourner l'écran de connexion. L'option « Démarrage et trousseau » garde en plus le mot de passe de session, chiffré par le TPM.
- **Sans puce TPM**, la clé est seulement liée au système installé.
- Dans un lieu peu sûr, préférez le mot de passe.

## Configuration requise

- Ubuntu 24.04 (GNOME 46) ou 26.04 (GNOME 50), ou un dérivé, avec GDM
- Une caméra infrarouge fournissant le format `GREY`. Pour vérifier : `binaires/facelogin-moteur camera`
- Un processeur x86_64
- Puce TPM 2.0 et Secure Boot conseillés

## Installation

Depuis l'archive `facelogin-VERSION-x86_64.tar.gz`, qui contient les programmes et les modèles :

```bash
sudo ./installer.sh
```

L'installateur vérifie l'ordinateur et les fichiers, essaie la caméra et la connexion par mot de passe, puis modifie GDM en dernier. En cas d'échec, il retire tout. Redémarrez ensuite, puis ouvrez l'application **Facelogin**.

| Action | Commande |
|---|---|
| Mettre à jour (retour automatique en cas d'échec) | `service/mettre-a-jour.sh` |
| Couper le visage pour tout l'ordinateur | `sudo facelogin-verrouillage desactiver` |
| Désinstaller et effacer tous les visages | `sudo ./desinstaller.sh` |

### Caméra

Le choix est enregistré dans `/opt/facelogin/camera.json`, modifiable s'il y a plusieurs caméras infrarouges. Si l'image reste noire, l'éclairage infrarouge n'est peut-être pas activé par Linux : voir [linux-enable-ir-emitter](https://github.com/EmixamPP/linux-enable-ir-emitter).

### Dépannage

- Journal : `journalctl -u facelogin -u facelogin-moteur -b`
- **Le visage ne marche plus après une mise à jour du BIOS ou des clés Secure Boot** : le TPM refuse l'ancienne clé. Désinstallez, réinstallez, puis enregistrez à nouveau votre visage.

## Fonctionnement

Tout ce qui est installé est écrit en Rust, sauf l'animation : GNOME Shell impose JavaScript.

| Élément | Rôle |
|---|---|
| `rust/service` | Service isolé : seul à détenir la clé et les visages chiffrés, il prend toutes les décisions. Pas d'accès à la caméra |
| `rust/moteur` | Caméra et analyse des images, dans un second service isolé sans accès à la clé ni aux visages |
| `rust/modele` | Lecteur des modèles de reconnaissance |
| `rust/pam`, `rust/assistant` | Lien avec la connexion Linux (PAM) |
| `rust/gdm` | Active ou coupe le visage dans GDM |
| `rust/ctl`, `rust/reglages` | Commande `facelogin-ctl` et application de réglages |
| `extension/` | Animation pour GNOME Shell |
| `reference/` | Première version, en Python et en C. Jamais installée : les essais vérifient que la version Rust donne les mêmes résultats |

## Compilation et essais

Il faut Rust 1.75 ou plus récent, `gcc` et `libpam0g-dev`. Les modèles convertis (`models/*.flm`) sont produits par `rust/modele/convertir.py`.

```bash
./preparer.sh archive                  # archive prête à installer
rust/essais/lancer.sh                  # toutes les comparaisons avec la version de référence (environnement Python .venv)
bash extension/essai/lancer.sh /tmp/essai   # animation, dans une session GNOME isolée
bash gui/essai/lancer.sh /tmp/essai         # application, avec un service simulé
service/mettre-a-jour.sh comptes       # installation réelle, plusieurs comptes (compte temporaire)
```

## Composants tiers

Modèles convertis dans le format de Facelogin et inclus dans l'archive, mais pas dans ce dépôt :

- [YuNet](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet), licence MIT
- [SFace](https://github.com/opencv/opencv_zoo/tree/main/models/face_recognition_sface), licence Apache 2.0
- [Face Landmarker de MediaPipe](https://ai.google.dev/edge/mediapipe/solutions/vision/face_landmarker), licence Apache 2.0

Bibliothèques Rust : voir `LICENCES-TIERS.md`.

## Licence

Copyright © 2026 AYARI Yacine

Facelogin est un logiciel libre, distribué sous la licence publique générale GNU, version 3 ou, à votre choix, toute version ultérieure (`GPL-3.0-or-later`). Toute personne qui distribue Facelogin, modifié ou non, doit en fournir le code source sous la même licence. Il est fourni **sans aucune garantie**. Texte complet : [LICENSE](LICENSE).
