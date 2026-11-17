//! The character classes (jobs) of the game: the name Grindwatch keeps for each (English, as the
//! English client writes it in the character window, "Priest"), and how the client writes it in
//! each of its languages in Latin letters, from its message table (`data\msgstringtable_ml.csv`
//! in `data.grf`: `MSI_<JOB>`, `MSI_<JOB>_W` and `MSI_JOB_<JOB>` in English, Portuguese, Spanish,
//! German, French, Indonesian, Turkish and Latin American Spanish, typos of the table included,
//! "Prieset", "Rouge"). The German client draws "Monk" in the Basic Information window
//! (I-Farm-Everything on 2026-10-16), the table has "Mönch" and "Monk" for it; both are here.
//!
//! A class counts only as one of these, spelled exactly: a read that is none of them is no class.

/// Every spelling the client has for a class, with the name kept for it.
const SPELLINGS: &[(&str, &str)] = &[
    ("Novice", "Novice"), ("Acemi", "Novice"), ("Aprendiz", "Novice"), ("Novato", "Novice"), ("Novize", "Novice"),
    ("Principiante", "Novice"), ("Swordman", "Swordman"), ("Espadachim", "Swordman"), ("Espadachín", "Swordman"),
    ("Kılıç Ustası", "Swordman"), ("Schwertkämpfer", "Swordman"), ("Swordsman", "Swordman"),
    ("Swordsman / Espadachim", "Swordman"), ("Épéiste", "Swordman"), ("Mage", "Mage"), ("Magician", "Mage"),
    ("Magier", "Mage"), ("Mago", "Mage"), ("Sihirbaz", "Mage"), ("Archer", "Archer"), ("Arqueiro", "Archer"),
    ("Arquero", "Archer"), ("Bogenschütze", "Archer"), ("Okçu", "Archer"), ("Acolyte", "Acolyte"),
    ("Acólito", "Acolyte"), ("Akolyth", "Acolyte"), ("Mürit", "Acolyte"), ("Merchant", "Merchant"),
    ("Händler", "Merchant"), ("Marchand", "Merchant"), ("Mercader", "Merchant"), ("Mercador", "Merchant"),
    ("Négociant", "Merchant"), ("Tüccar", "Merchant"), ("Thief", "Thief"), ("Dieb", "Thief"), ("Hırsız", "Thief"),
    ("Ladrão", "Thief"), ("Ladrón", "Thief"), ("Voleur", "Thief"), ("Knight", "Knight"), ("Caballero", "Knight"),
    ("Cavaleiro", "Knight"), ("Chevalier", "Knight"), ("Ritter", "Knight"), ("Şövalye", "Knight"),
    ("Priest", "Priest"), ("Prieset", "Priest"), ("Priester", "Priest"), ("Prêtre", "Priest"), ("Rahip", "Priest"),
    ("Sacerdote", "Priest"), ("Wizard", "Wizard"), ("Bruxo", "Wizard"), ("Büyücü", "Wizard"),
    ("Feiticeiro", "Wizard"), ("Hechicero", "Wizard"), ("Sorcier", "Wizard"), ("Wizerd", "Wizard"),
    ("Zauberer", "Wizard"), ("Blacksmith", "Blacksmith"), ("BlackSmith", "Blacksmith"), ("Demirci", "Blacksmith"),
    ("Ferreiro", "Blacksmith"), ("Forgeron", "Blacksmith"), ("Herrero", "Blacksmith"), ("Schmied", "Blacksmith"),
    ("Hunter", "Hunter"), ("Avcı", "Hunter"), ("Cazador", "Hunter"), ("Caçador", "Hunter"), ("Chasseur", "Hunter"),
    ("Jäger", "Hunter"), ("Assassin", "Assassin"), ("Asesino", "Assassin"), ("Assassine", "Assassin"),
    ("Assassino", "Assassin"), ("Mercenário", "Assassin"), ("Suikastçı", "Assassin"), ("Crusader", "Crusader"),
    ("Croisé", "Crusader"), ("Cruzada", "Crusader"), ("Cruzado", "Crusader"), ("Kreuzritter", "Crusader"),
    ("Seferci", "Crusader"), ("Templário", "Crusader"), ("Monk", "Monk"), ("Keşiş", "Monk"), ("Moine", "Monk"),
    ("Monge", "Monk"), ("Monja", "Monk"), ("Monje", "Monk"), ("Mönch", "Monk"), ("Sage", "Sage"), ("Bilge", "Sage"),
    ("Sabio", "Sage"), ("Sábio", "Sage"), ("Weiser", "Sage"), ("Rogue", "Rogue"), ("Arruaceiro", "Rogue"),
    ("Haydut", "Rogue"), ("Pícara", "Rogue"), ("Pícaro", "Rogue"), ("Roublard", "Rogue"), ("Rouge", "Rogue"),
    ("Schurke", "Rogue"), ("Alchemist", "Alchemist"), ("Alchimiste", "Alchemist"), ("Alquimista", "Alchemist"),
    ("Simyacı", "Alchemist"), ("Bard", "Bard"), ("Barde", "Bard"), ("Bardo", "Bard"), ("Ozan", "Bard"),
    ("Dancer", "Dancer"), ("Bailarina", "Dancer"), ("Danseuse", "Dancer"), ("Dansçı", "Dancer"),
    ("Dançarina", "Dancer"), ("Odalisca", "Dancer"), ("Tänzerin", "Dancer"), ("Super Novice", "Super Novice"),
    ("Super Aprendiz", "Super Novice"), ("Supernovato", "Super Novice"), ("Supernovize", "Super Novice"),
    ("Súper Principiante", "Super Novice"), ("Süper Acemi", "Super Novice"), ("High Novice", "High Novice"),
    ("Alto Principiante", "High Novice"), ("Aprendiz Avançado", "High Novice"), ("Aprendiz avanzado", "High Novice"),
    ("High-Novize", "High Novice"), ("Kıdemli Acemi", "High Novice"), ("Novata avanzada", "High Novice"),
    ("Novato avanzado", "High Novice"), ("Novice High", "High Novice"), ("Novice supérieur", "High Novice"),
    ("Novice Élite", "High Novice"), ("Principiante trascendente", "High Novice"), ("Sumo Aprendiz", "High Novice"),
    ("High Swordman", "High Swordman"), ("Espadachim Avançado", "High Swordman"),
    ("Espadachina avanzada", "High Swordman"), ("Espadachín alto", "High Swordman"),
    ("Espadachín avanzado", "High Swordman"), ("Espadachín trascendente", "High Swordman"),
    ("High-Schwertkämpfer", "High Swordman"), ("Kıdemli Kılıç Ustası", "High Swordman"),
    ("Swordman High", "High Swordman"), ("Swordsman / Espadachim Superior", "High Swordman"),
    ("Swordsman High", "High Swordman"), ("Épéiste supérieur", "High Swordman"), ("Épéiste Élite", "High Swordman"),
    ("High Mage", "High Mage"), ("High-Magier", "High Mage"), ("Kıdemli Sihirbaz", "High Mage"),
    ("Maga avanzada", "High Mage"), ("Mage High", "High Mage"), ("Mage supérieur", "High Mage"),
    ("Mage Élite", "High Mage"), ("Magician High", "High Mage"), ("Mago Avançado", "High Mage"),
    ("Mago Superior", "High Mage"), ("Mago alto", "High Mage"), ("Mago avanzado", "High Mage"),
    ("Mago trascendente", "High Mage"), ("High Archer", "High Archer"), ("Archer High", "High Archer"),
    ("Archer supérieur", "High Archer"), ("Archer Élite", "High Archer"), ("Arqueiro Avançado", "High Archer"),
    ("Arqueiro Superior", "High Archer"), ("Arquera avanzada", "High Archer"), ("Arquero alto", "High Archer"),
    ("Arquero avanzado", "High Archer"), ("Arquero trascendente", "High Archer"),
    ("High-Bogenschütze", "High Archer"), ("Kıdemli Okçu", "High Archer"), ("High Acolyte", "High Acolyte"),
    ("Acolyte High", "High Acolyte"), ("Acolyte supérieur", "High Acolyte"), ("Acolyte Élite", "High Acolyte"),
    ("Acólita avanzada", "High Acolyte"), ("Acólito Avançado", "High Acolyte"), ("Acólito avanzado", "High Acolyte"),
    ("Acólito trascendente", "High Acolyte"), ("Alto Acólito", "High Acolyte"), ("High-Akolyth", "High Acolyte"),
    ("Kıdemli Mürit", "High Acolyte"), ("Sumo Acólito", "High Acolyte"), ("High Merchant", "High Merchant"),
    ("Alto Mercader", "High Merchant"), ("High-Händler", "High Merchant"), ("Kıdemli Tüccar", "High Merchant"),
    ("Marchand supérieur", "High Merchant"), ("Marchand Élite", "High Merchant"),
    ("Mercader avanzado", "High Merchant"), ("Mercader trascendente", "High Merchant"),
    ("Mercadera avanzada", "High Merchant"), ("Mercador Avançado", "High Merchant"),
    ("Merchant High", "High Merchant"), ("Sumo Mercador", "High Merchant"), ("High Thief", "High Thief"),
    ("Alto Ladrón", "High Thief"), ("High-Dieb", "High Thief"), ("Kıdemli Hırsız", "High Thief"),
    ("Ladrona avanzada", "High Thief"), ("Ladrão Avançado", "High Thief"), ("Ladrón avanzado", "High Thief"),
    ("Ladrón trascendente", "High Thief"), ("Sumo Ladrão", "High Thief"), ("Thief High", "High Thief"),
    ("Voleur supérieur", "High Thief"), ("Voleur Élite", "High Thief"), ("Lord Knight", "Lord Knight"),
    ("Caballero Lord", "Lord Knight"), ("Kıdemli Şövalye", "Lord Knight"), ("Lord Caballero", "Lord Knight"),
    ("Lord-Ritter", "Lord Knight"), ("Lorde", "Lord Knight"), ("Lorde Cavaleiro", "Lord Knight"),
    ("Seigneur Chevalier", "Lord Knight"), ("Seigneur chevalier", "Lord Knight"), ("High Priest", "High Priest"),
    ("Grand prêtre", "High Priest"), ("High-Priester", "High Priest"), ("Kıdemli Rahip", "High Priest"),
    ("Suma sacerdotisa", "High Priest"), ("Sumo Sacerdote", "High Priest"), ("Sumo sacerdote", "High Priest"),
    ("High Wizard", "High Wizard"), ("Archimaga", "High Wizard"), ("Arquimago", "High Wizard"),
    ("Gran Hechicero", "High Wizard"), ("Gran hechicero", "High Wizard"), ("Gran mago", "High Wizard"),
    ("Grand Sorcier", "High Wizard"), ("Grand sorcier", "High Wizard"), ("High-Zauberer", "High Wizard"),
    ("Kıdemli Büyücü", "High Wizard"), ("Whitesmith", "Whitesmith"), ("Kıdemli Demirci", "Whitesmith"),
    ("Maestra herrera", "Whitesmith"), ("Maestro Herrero", "Whitesmith"), ("Maestro herrero", "Whitesmith"),
    ("Maitre forgeron", "Whitesmith"), ("Mastersmith", "Whitesmith"), ("Maître forgeron", "Whitesmith"),
    ("Mestre Ferreiro", "Whitesmith"), ("Weißschmied", "Whitesmith"), ("White Smith", "Whitesmith"),
    ("Sniper", "Sniper"), ("Atirador de Elite", "Sniper"), ("Francotirador", "Sniper"), ("Francotiradora", "Sniper"),
    ("Keskin Nişancı", "Sniper"), ("Scharfschütze", "Sniper"), ("Tireur d'élite", "Sniper"),
    ("Assassin Cross", "Assassin Cross"), ("Algoz", "Assassin Cross"), ("Asesina de élite", "Assassin Cross"),
    ("Asesino Cross", "Assassin Cross"), ("Assassin de la Croix", "Assassin Cross"),
    ("Assassinenkreuz", "Assassin Cross"), ("Assassino Cross", "Assassin Cross"), ("Cruz Asesina", "Assassin Cross"),
    ("Melez Suikastçı", "Assassin Cross"), ("Paladin", "Paladin"), ("Paladina", "Paladin"), ("Paladino", "Paladin"),
    ("Paladín", "Paladin"), ("Champion", "Champion"), ("Campeona", "Champion"), ("Campeão", "Champion"),
    ("Campeón", "Champion"), ("Mestre", "Champion"), ("Şampiyon", "Champion"), ("Professor", "Professor"),
    ("Erudito", "Professor"), ("Profesor", "Professor"), ("Profesora", "Professor"), ("Professeur", "Professor"),
    ("Profesör", "Professor"), ("Scholar", "Professor"), ("Érudit", "Professor"), ("Stalker", "Stalker"),
    ("Acechador", "Stalker"), ("Acechadora", "Stalker"), ("Desordeiro", "Stalker"), ("Perseguidor", "Stalker"),
    ("Rôdeur", "Stalker"), ("Takipçi", "Stalker"), ("Creator", "Creator"), ("Biochemist", "Creator"),
    ("Bioquímico", "Creator"), ("Creador", "Creator"), ("Creadora", "Creator"), ("Criador", "Creator"),
    ("Créateur", "Creator"), ("Schöpfer", "Creator"), ("Yaratıcı", "Creator"), ("Clown", "Clown"),
    ("Menestrel", "Clown"), ("Ministril", "Clown"), ("Palhaço", "Clown"), ("Palyaço", "Clown"), ("Payaso", "Clown"),
    ("Trovador", "Clown"), ("Gypsy", "Gypsy"), ("Bohémien", "Gypsy"), ("Cigana", "Gypsy"), ("Gitana", "Gypsy"),
    ("Çingene", "Gypsy"), ("Gunslinger", "Gunslinger"), ("Pistoleiro", "Gunslinger"), ("Pistolero", "Gunslinger"),
    ("Revolverheld", "Gunslinger"), ("Silahşor", "Gunslinger"), ("Ninja", "Ninja"), ("Taekwon", "Taekwon"),
    ("(Garçon/Fille) Taekwon", "Taekwon"), ("Chico/Chica Taekwon", "Taekwon"), ("Rapaz/Rapariga Taekwon", "Taekwon"),
    ("Taekwon Boy/Girl", "Taekwon"), ("Taekwon Oğlan/Kız", "Taekwon"), ("Taekwon-Junge/Mädchen", "Taekwon"),
    ("Taekwondista", "Taekwon"), ("Star Gladiator", "Star Gladiator"), ("Gladiador Estelar", "Star Gladiator"),
    ("Maestro Taekwon", "Star Gladiator"), ("Maître Taekwon", "Star Gladiator"),
    ("Mestre Taekwon", "Star Gladiator"), ("Sternengladiator", "Star Gladiator"),
    ("Taekwon Master", "Star Gladiator"), ("Taekwon Ustası", "Star Gladiator"), ("Soul Linker", "Soul Linker"),
    ("Lien d’âmes", "Soul Linker"), ("Ruh Bağlayıcı", "Soul Linker"), ("Seelenbinder", "Soul Linker"),
    ("Vinculador de Almas", "Soul Linker"), ("Vinculador de almas", "Soul Linker"),
];

/// The name kept for the class the client writes as `text` (exactly one of its spellings, spaces
/// around it aside); `None` for anything else.
pub fn canonical(text: &str) -> Option<&'static str> {
    let text = text.trim();
    SPELLINGS.iter().find(|(s, _)| *s == text).map(|(_, c)| *c)
}

/// Whether an OCR read is the name of a class in one of the client's spellings, case aside: the
/// row under a character window's name, read as the name. A name row OCR lost or the game drew
/// empty (a name of characters it draws as nothing) leaves the class as the window's first row:
/// "Merchant", "Sage" and "priest" stood in the user's name book as characters that way.
pub fn is_class_read(text: &str) -> bool {
    let text = text.trim().to_lowercase();
    SPELLINGS.iter().any(|(s, _)| s.to_lowercase() == text)
}

/// Whether `class` is one of the names kept (what the market server takes from a tracker).
pub fn known(class: &str) -> bool {
    SPELLINGS.iter().any(|(_, c)| *c == class)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_reads_are_no_names() {
        for read in ["Blacksmith", "priest", " Sage ", "MERCHANT", "Schmied"] {
            assert!(is_class_read(read), "{read}");
        }
        for read in ["ThisIsAFK!", "I-Farm-Everything", "Blacksmith2", "(Blacksmith)"] {
            assert!(!is_class_read(read), "{read}");
        }
    }

    #[test]
    fn every_language_gives_the_english_name() {
        for (text, class) in [("Priest", "Priest"), ("Priester", "Priest"), ("Prêtre", "Priest"), ("Sacerdote", "Priest"), ("Rahip", "Priest"), ("Prieset", "Priest"), ("Monk", "Monk"), ("Mönch", "Monk"), ("Magician", "Mage"), ("Mage", "Mage"), ("Rouge", "Rogue"), ("Kılıç Ustası", "Swordman"), (" Wizard ", "Wizard"), ("Sage", "Sage")] {
            assert_eq!(canonical(text), Some(class), "{text}");
        }
        for text in ["priest", "Pries", "Priest!", "", "ThisIsAFK!", "Lv.66"] {
            assert_eq!(canonical(text), None, "{text}");
        }
    }

    #[test]
    fn the_names_kept_are_their_own_spelling() {
        for (_, class) in SPELLINGS {
            assert_eq!(canonical(class), Some(*class), "{class}");
            assert!(known(class));
        }
        assert!(!known("Priester") && !known("") && !known("Rouge"));
    }
}
