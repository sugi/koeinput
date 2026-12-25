use anyhow::{Result, anyhow};
use koeinput_core::config::{Paths, load};
use koeinput_core::postprocess::{AddOutcome, remove_entry};
use koeinput_core::terms::{
    Term, TermList, add_term, disable_term, effective, load_terms, split_list,
};
use std::path::Path;

fn read(path: &Path) -> Result<TermList> {
    let loaded = load_terms(path).map_err(|e| anyhow!("reading {}: {e}", path.display()))?;
    for w in &loaded.warnings {
        eprintln!("{w}");
    }
    Ok(loaded.list)
}

fn builtin(paths: &Paths) -> Result<TermList> {
    let cfg = load(&paths.config_file)
        .map_err(|e| anyhow!("reading {}: {e}", paths.config_file.display()))?;
    let list = read(&paths.builtin_terms_file)?;
    Ok(if cfg.builtin_terms {
        list
    } else {
        list.without_terms()
    })
}

fn print(term: &Term) {
    let mut line = format!("{}\t{}", term.written, term.readings.join(","));
    if !term.context.is_empty() {
        line = format!("{line}\t{}", term.context.join(","));
    }
    println!("{line}");
}

pub fn add(paths: &Paths, term: &str, readings: &[String], context: &[String]) -> Result<()> {
    let split = |args: &[String]| args.iter().flat_map(|a| split_list(a)).collect();
    let entry = Term {
        written: term.into(),
        readings: split(readings),
        context: split(context),
    };
    let done = match add_term(&paths.terms_file, &entry)? {
        AddOutcome::Added => "added",
        AddOutcome::Replaced => "replaced",
    };
    println!("{done} {term} <- {}", entry.readings.join(", "));
    Ok(())
}

pub fn remove(paths: &Paths, term: &str) -> Result<()> {
    if remove_entry(&paths.terms_file, term)? {
        println!("removed {term}");
        return Ok(());
    }
    let hint = if builtin(paths)?.terms.iter().any(|t| t.written == term) {
        format!("; to turn the built-in term off, run `koeinput term disable \"{term}\"`")
    } else {
        String::new()
    };
    Err(anyhow!("no entry for {term}{hint}"))
}

pub fn disable(paths: &Paths, term: &str) -> Result<()> {
    if !builtin(paths)?.terms.iter().any(|t| t.written == term) {
        return Err(anyhow!(
            "no built-in term {term}; `koeinput term list --all` shows them"
        ));
    }
    disable_term(&paths.terms_file, term)?;
    println!("disabled {term}");
    Ok(())
}

pub fn list(paths: &Paths, all: bool) -> Result<()> {
    let user = read(&paths.terms_file)?;
    if all {
        effective(&user, &builtin(paths)?).for_each(print);
    } else {
        user.terms.iter().for_each(print);
    }
    Ok(())
}
