# Feuille de route — API Rust

Point du 28 décembre 2026 sur la révision `b6a73bb`. Les éléments cochés figurent dans le dépôt. Les cases ouvertes proposent des travaux ou des vérifications pour la prochaine livraison.

## Changements récents

- [x] **28 décembre · `b6a73bb`** — Retrait de la génération OpenAPI. [L’inventaire des routes](tests/route_inventory.rs) compare les déclarations Rust, le contrat HTTP, les droits admin et les collections Postman FR/EN.
- [x] **28 décembre · `81de5af`** — Limitation des requêtes simultanées et des corps JSON, contrôle des compteurs Valkey, plafonnement de la recherche de profils et séparation de la clé des curseurs. Les challenges de revue Google Play sont à usage unique.
- [x] **27 décembre · `a6c2646`, `4bca188`, `0117705`** — Passage à Rust 1.100 et SQLx 0.9.1, remplacement de Chrono par `time`, centralisation des horloges et de la sérialisation des dates.

## Corrections et ajouts proposés

- [ ] **Aligner les versions de Flutter.** Le [workflow interprojets](.github/workflows/release-contracts.yml) fixe encore 3.50.3 et la CI mobile utilise 3.50.4. Aligner les versions et confirmer que le test Flutter du contrat passe avec le verrou de dépendances de l’app.
- [ ] **Couvrir les pages vides de bout en bout.** Préparer des données de test qui épuisent le budget de recherche avant le premier profil éligible. Vérifier avec l’app que le curseur avance et que ce profil finit par apparaître une seule fois.
- [ ] **Raccorder les alertes.** Selon le [guide de supervision](docs/operations/observability.md), le déploiement Compose ne définit aucun destinataire. Une fois le canal d’astreinte choisi, vérifier la réception puis la résolution d’une alerte de test.

## Tests à effectuer

- [ ] **Contrat HTTP** — Lancer `cargo test --locked --test route_inventory --test http_contract --test profiles_contract --test discovery_contract`. Contrôler les réponses de saturation et la poursuite du feed après une page vide.
- [ ] **Services isolés** — Suivre [les suites d’intégration](tests/README.md) pour `discovery_postgres`, `play_review_postgres`, `redis_integration` et `photo_codec`. Contrôler notamment le refus du second usage d’un challenge et la libération des ressources après expiration.
- [ ] **Plusieurs répliques** — En recette, vérifier qu’un curseur émis par une instance reste utilisable sur une autre avec la [même clé de découverte](docs/deployment/production-secrets.md). Tester séparément la rotation JWT et celle de la clé de découverte. Seule la seconde doit provoquer `invalid_cursor` sur un curseur encore valide.
- [ ] **Livraison coordonnée** — Exécuter le workflow interprojets avec les trois SHA complets des clients. Sur une base de recette migrée, suivre la [vérification de livraison](docs/deployment/integration.md) pour les six fiches, les quatre consentements et la lecture d’une archive. Consigner les quatre révisions et les résultats.
