# Intégrer et livrer l’API

[Contrat HTTP](../api/http-contract.md) · [Déploiement](container-deployment.md) · [Tests](../../tests/README.md)

## Repères par client

| Accès | Contrôles de l’API |
| --- | --- |
| Mobile | JWT, rotation de session, versions du consentement et pagination par curseur |
| Administration | Origine WebAuthn, RP ID, cookie de session, authentification récente et permissions |
| Compte web | Origine exacte, challenge OTP et cookie distinct de la session administrative |
| Lecture publique | Langue, identifiant d’édition, empreinte du document et réponse 404 pour une édition inconnue |

Les exemples de profil sont conservés dans [les tests du dépôt](../../tests/contract/shared-profiles.json).
Vérifier le contrat et les permissions après tout changement de route.

```bash
cargo test --locked --test route_inventory --test http_contract --test profiles_contract --test discovery_contract
```

## Première installation

1. Préparer les [secrets](production-secrets.md), les [rôles](../database/postgres-roles.md) et les réseaux.
2. Démarrer [la pile de production](container-deployment.md#production). Vérifier que les services ponctuels
   `migrate`, `rustfs-init` et `storage-init` sont sortis avec succès.
3. Configurer les tâches périodiques et la synchronisation initiale des numéros publics.
4. Suivre [l’amorçage du catalogue](../database/legal-catalog.md#installation-vierge-et-publications-suivantes)
   avant l’ouverture des inscriptions.

## Mettre à jour une installation existante

Depuis le dépôt de l’API, après livraison de la révision retenue, suivre la
[procédure PostgreSQL](../database/adoption.md). Vérifier la compatibilité des sauvegardes,
des clés et des images avant la coupure. Le script de déploiement s’applique à une pile
mono-hôte existante. Pour les autres topologies, suivre [la mise à jour manuelle](container-deployment.md#mise-a-jour).

## Vérifier la livraison

Vérifier la disponibilité, les quatre décisions ouvertes à l’inscription et la lecture publique.
Utiliser l’origine de l’API déployée dans `API_BASE_URL`.

```bash
curl -fsS "$API_BASE_URL/health/ready" | jq -e '.status == "ready"'
curl -fsS -H 'Accept-Language: fr' "$API_BASE_URL/api/legal/documents" | jq -e '.documents | length == 4'
curl -fsS "$API_BASE_URL/api/public/legal?slug=terms-of-use&language=fr" | jq '{slug, language, version, sha256}'
```

En recette isolée, tester les conflits de version, la révocation de session, les
droits administratifs et les publications. Vérifier [les fournisseurs activés](container-deployment.md#validation-de-la-livraison)
avec les comptes de test prévus à cet effet.
