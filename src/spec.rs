use std::fmt;
use thiserror::Error;

/// Erros de parsing e validação de especificações de pacotes.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SpecError {
    #[error("empty specification; expected format: [alias=]owner/repo@version")]
    Empty,

    #[error("invalid specification '{0}': missing '@' separator for version/ref")]
    MissingVersionSeparator(String),

    #[error("invalid specification '{0}': expected 'owner/repo' before '@'")]
    InvalidRepoFormat(String),

    #[error(
        "invalid alias '{0}': use only letters, numbers, '.', '_' or '-' (cannot start with '.' or '-')"
    )]
    InvalidAlias(String),

    #[error(
        "invalid owner '{0}': use only letters, numbers, '_' or '-' (cannot start or end with '-')"
    )]
    InvalidOwner(String),

    #[error("invalid repository name '{0}': use only letters, numbers, '.', '_' or '-'")]
    InvalidRepo(String),

    #[error("invalid reference/version '{0}'")]
    InvalidReference(String),
}

/// Especificação de um pacote no GitHub (`owner/repo@reference`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSpec {
    pub owner: String,
    pub repo: String,
    pub reference: String,
}

impl PackageSpec {
    /// Faz o parse e validação de uma especificação no formato `owner/repo@versao`.
    pub fn parse(input: &str) -> Result<Self, SpecError> {
        if input.is_empty() {
            return Err(SpecError::Empty);
        }

        let (repo_part, reference) = input
            .split_once('@')
            .ok_or_else(|| SpecError::MissingVersionSeparator(input.to_string()))?;

        let (owner, repo) = repo_part
            .split_once('/')
            .ok_or_else(|| SpecError::InvalidRepoFormat(input.to_string()))?;

        if repo.contains('/') {
            return Err(SpecError::InvalidRepoFormat(input.to_string()));
        }

        validate_owner(owner)?;
        validate_repo(repo)?;
        validate_reference(reference)?;

        Ok(Self {
            owner: owner.to_string(),
            repo: repo.to_string(),
            reference: reference.to_string(),
        })
    }

    /// Retorna a origem no formato `owner/repo`.
    pub fn source(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// Retorna a URL de download do tarball HTTP do GitHub.
    pub fn tarball_url(&self) -> String {
        format!(
            "https://github.com/{}/{}/archive/{}.tar.gz",
            self.owner, self.repo, self.reference
        )
    }
}

impl fmt::Display for PackageSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}@{}", self.owner, self.repo, self.reference)
    }
}

/// Especificação de dependência aceita por `abi add`, com alias opcional (`[alias=]owner/repo@versao`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencySpec {
    pub alias: String,
    pub package: PackageSpec,
}

impl DependencySpec {
    /// Faz o parse de `owner/repo@versao` ou `alias=owner/repo@versao`.
    /// Quando o alias é omitido, utiliza o nome do repositório como alias padrão.
    pub fn parse(input: &str) -> Result<Self, SpecError> {
        if input.is_empty() {
            return Err(SpecError::Empty);
        }

        if let Some((alias_part, rest)) = input.split_once('=') {
            validate_alias(alias_part)?;
            let package = PackageSpec::parse(rest)?;
            Ok(Self {
                alias: alias_part.to_string(),
                package,
            })
        } else {
            let package = PackageSpec::parse(input)?;
            validate_alias(&package.repo)?;
            Ok(Self {
                alias: package.repo.clone(),
                package,
            })
        }
    }
}

pub fn validate_alias(alias: &str) -> Result<(), SpecError> {
    if alias.is_empty()
        || alias == "."
        || alias == ".."
        || alias.starts_with('.')
        || alias.starts_with('-')
        || alias.contains("..")
        || !alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(SpecError::InvalidAlias(alias.to_string()));
    }
    Ok(())
}

fn validate_owner(owner: &str) -> Result<(), SpecError> {
    if owner.is_empty()
        || owner.starts_with('-')
        || owner.ends_with('-')
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(SpecError::InvalidOwner(owner.to_string()));
    }
    Ok(())
}

fn validate_repo(repo: &str) -> Result<(), SpecError> {
    if repo.is_empty()
        || repo == "."
        || repo == ".."
        || repo.contains("..")
        || !repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(SpecError::InvalidRepo(repo.to_string()));
    }
    Ok(())
}

fn validate_reference(reference: &str) -> Result<(), SpecError> {
    if reference.is_empty()
        || reference.starts_with('/')
        || reference.ends_with('/')
        || reference.starts_with('.')
        || reference.ends_with('.')
        || reference.contains("..")
        || reference.contains("//")
        || reference.contains('@')
        || !reference
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'+'))
    {
        return Err(SpecError::InvalidReference(reference.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_semver_tag() {
        let dep = DependencySpec::parse("owner/repo@v1.0.0").unwrap();
        assert_eq!(dep.alias, "repo");
        assert_eq!(dep.package.owner, "owner");
        assert_eq!(dep.package.repo, "repo");
        assert_eq!(dep.package.reference, "v1.0.0");
        assert_eq!(dep.package.source(), "owner/repo");
        assert_eq!(
            dep.package.tarball_url(),
            "https://github.com/owner/repo/archive/v1.0.0.tar.gz"
        );
    }

    #[test]
    fn parse_valid_semver_prerelease_and_build() {
        let pkg = PackageSpec::parse("acme/sdk@v2.1.0-rc.1+build.42").unwrap();
        assert_eq!(pkg.reference, "v2.1.0-rc.1+build.42");
        assert_eq!(pkg.to_string(), "acme/sdk@v2.1.0-rc.1+build.42");
    }

    #[test]
    fn parse_valid_branch_with_slash() {
        let dep = DependencySpec::parse("acme/core-utils@feat/nova-api").unwrap();
        assert_eq!(dep.alias, "core-utils");
        assert_eq!(dep.package.owner, "acme");
        assert_eq!(dep.package.repo, "core-utils");
        assert_eq!(dep.package.reference, "feat/nova-api");
        assert_eq!(
            dep.package.tarball_url(),
            "https://github.com/acme/core-utils/archive/feat/nova-api.tar.gz"
        );
    }

    #[test]
    fn parse_valid_commit_sha_short_and_long() {
        let short = PackageSpec::parse("acme/legacy@9f8c2a1").unwrap();
        assert_eq!(short.reference, "9f8c2a1");

        let long_sha = "9f8c2a1b4e5d6f7a8b9c0d1e2f3a4b5c6d7e8f9a";
        let long = PackageSpec::parse(&format!("acme/legacy@{long_sha}")).unwrap();
        assert_eq!(long.reference, long_sha);
    }

    #[test]
    fn parse_valid_explicit_alias() {
        let dep = DependencySpec::parse("meu_pkg=owner/repo@v1.0.0").unwrap();
        assert_eq!(dep.alias, "meu_pkg");
        assert_eq!(dep.package.owner, "owner");
        assert_eq!(dep.package.repo, "repo");
        assert_eq!(dep.package.reference, "v1.0.0");
    }

    #[test]
    fn parse_valid_alias_with_hyphen_and_dot() {
        let dep = DependencySpec::parse("my-pkg.v2=org-1/repo.rs@main").unwrap();
        assert_eq!(dep.alias, "my-pkg.v2");
        assert_eq!(dep.package.owner, "org-1");
        assert_eq!(dep.package.repo, "repo.rs");
        assert_eq!(dep.package.reference, "main");
    }

    #[test]
    fn reject_empty_string() {
        assert_eq!(PackageSpec::parse(""), Err(SpecError::Empty));
        assert_eq!(DependencySpec::parse(""), Err(SpecError::Empty));
    }

    #[test]
    fn reject_missing_at_separator() {
        assert!(matches!(
            PackageSpec::parse("owner/repo"),
            Err(SpecError::MissingVersionSeparator(_))
        ));
        assert!(matches!(
            DependencySpec::parse("alias=owner/repo"),
            Err(SpecError::MissingVersionSeparator(_))
        ));
    }

    #[test]
    fn reject_missing_slash_or_extra_slash() {
        assert!(matches!(
            PackageSpec::parse("owner@v1.0.0"),
            Err(SpecError::InvalidRepoFormat(_))
        ));
        assert!(matches!(
            PackageSpec::parse("a/b/c@v1.0.0"),
            Err(SpecError::InvalidRepoFormat(_))
        ));
    }

    #[test]
    fn reject_empty_components() {
        assert!(matches!(
            PackageSpec::parse("/repo@v1.0.0"),
            Err(SpecError::InvalidOwner(_))
        ));
        assert!(matches!(
            PackageSpec::parse("owner/@v1.0.0"),
            Err(SpecError::InvalidRepo(_))
        ));
        assert!(matches!(
            PackageSpec::parse("owner/repo@"),
            Err(SpecError::InvalidReference(_))
        ));
        assert!(matches!(
            DependencySpec::parse("=owner/repo@v1.0.0"),
            Err(SpecError::InvalidAlias(_))
        ));
    }

    #[test]
    fn reject_invalid_characters_and_path_traversal() {
        let invalid_specs = [
            "owner/repo@v1.0.0 ",
            " owner/repo@v1.0.0",
            "owner/repo@v1.0.0@extra",
            "owner/repo@../main",
            "owner/repo@feat//api",
            "owner/repo@/main",
            "owner/repo@main/",
            "owner/repo@v1?query=1",
            "owner/repo@v1#frag",
            "-owner/repo@main",
            "owner-/repo@main",
            "owner/..@main",
            "owner/.@main",
            "owner/repo$name@main",
        ];

        for spec in invalid_specs {
            assert!(
                PackageSpec::parse(spec).is_err(),
                "esperava erro para especificação inválida: '{spec}'"
            );
        }
    }

    #[test]
    fn reject_invalid_aliases() {
        let invalid_aliases = [
            "bad/alias=owner/repo@v1.0.0",
            "-bad=owner/repo@v1.0.0",
            ".hidden=owner/repo@v1.0.0",
            "bad alias=owner/repo@v1.0.0",
            "a=b=owner/repo@v1.0.0",
        ];

        for spec in invalid_aliases {
            assert!(
                DependencySpec::parse(spec).is_err(),
                "esperava erro para alias inválido: '{spec}'"
            );
        }
    }
}
