//! Titles that a household has, or that somebody offers it. Each has a poster.

use super::poster;
use crate::origins::Title;
use std::sync::LazyLock;
use uuid::Uuid;

/// Those that a provider offers in 4K, the newest first. Behind the year is
/// the language that it says, and where each one stands.
const OFFERED: &str = "\
    The Fall 2006 en?|Annihilation 2018 de*|In the Mood for Love 2000 zh-|\
    Blade Runner 2049 2017 de+|Chungking Express 1994 zh-|Nosferatu 2024 de+|\
    City of God 2002 pt-|Akira 1988 de+|Ran 1985 de?|Spirited Away 2001 de*|\
    Parasite 2019 de+|Cléo from 5 to 7 1962 fr-|Arrival 2016 de*|\
    Playtime 1967 fr-|Sinners 2025 de+|Children of Men 2006 de+|Roma 2018 es-|\
    The Grand Budapest Hotel 2014 de+|Amélie 2001 frx|The Wild Robot 2024 de+|\
    Solaris 1972 de?|La Haine 1995 fr-|Conclave 2024 de+|Ex Machina 2014 de+|\
    The 400 Blows 1959 fr-|Howl's Moving Castle 2004 de+|\
    Portrait of a Lady on Fire 2019 fr-|Suspiria 1977 de?|\
    Good Bye Lenin! 2003 de+|Isle of Dogs 2018 de+|The Seventh Seal 1957 sv-|\
    The Brutalist 2024 de+|Drive My Car 2021 ja-|Princess Mononoke 1997 de+|\
    Metropolis 1927 de?|The Great Beauty 2013 it-|\
    The Phoenician Scheme 2025 de+|Petite Maman 2021 fr-|\
    Moonrise Kingdom 2012 de+|Stalker 1979 ru-|My Neighbor Totoro 1988 de+|\
    The Lives of Others 2006 de+|A Separation 2011 fa-|Paddington 2 2017 de+|\
    Persepolis 2007 fr-|Wolfwalkers 2020 de+|Cinema Paradiso 1988 de+|\
    Fantastic Mr. Fox 2009 de*|Seven Samurai 1954 ja-|Perfect Days 2023 de+|\
    All We Imagine as Light 2024 ml-|The Iron Giant 1999 de+|\
    Kiki's Delivery Service 1989 de?|Run Lola Run 1998 de+|\
    Shoplifters 2018 de+|Fallen Leaves 2023 fi-|The Truman Show 1998 de+|\
    No Other Choice 2025 de+|Her 2013 de?|Sentimental Value 2025 de+|\
    Lost in Translation 2003 de+|Toni Erdmann 2016 de+|Ponyo 2008 de+|\
    Song of the Sea 2014 de+|The Worst Person in the World 2021 de+|\
    Pan's Labyrinth 2006 de+|Bugonia 2025 de+|Another Round 2020 de+|\
    The Secret of Kells 2009 de+|Chicken Run 2000 de+|Mickey 17 2025 de+|\
    Flow 2024 de+|The Red Turtle 2016 de+|The Seed of the Sacred Fig 2024 de+|\
    A Real Pain 2024 de+|Wings of Desire 1987 de?|Anatomy of a Fall 2023 de+|\
    The Lighthouse 2019 en+|Aftersun 2022 en+|Moon 2009 en+|\
    The Holdovers 2023 en+|Hamnet 2025 en+|Anora 2024 enx|Past Lives 2023 en+|\
    Dune 2021 de*";
/// Others that a library has, or that come from elsewhere.
const OTHERS: &str = "\
    Moonlight 2016|Casablanca 1942|Lady Bird 2017|Das Boot 1981|\
    The Piano 1993|Magnolia 1999|Nomadland 2020|12 Angry Men 1957|\
    Paterson 2016|Undine 2020|The Favourite 2018|Phoenix 2014|Boyhood 2014|\
    The Tin Drum 1979|Columbus 2017|There Will Be Blood 2007|Carol 2015|\
    System Crasher 2019|The Apartment 1960|Days of Heaven 1978|Tár 2022|\
    Minari 2020|Transit 2018|Brooklyn 2015|Barry Lyndon 1975|Victoria 2015|\
    The Father 2020|Great Freedom 2021|Little Women 2019|Citizen Kane 1941|\
    A Ghost Story 2017|Phantom Thread 2017|In the Aisles 2018|Gattaca 1997|\
    Women Talking 2022|Before Sunrise 1995|The Zone of Interest 2023|\
    The Straight Story 1999|Passing 2021|Room 2015|The White Ribbon 2009|\
    The Florida Project 2017|Nowhere in Africa 2001|The Hours 2002|\
    Manchester by the Sea 2016|Sunset Boulevard 1950|Gundermann 2018|\
    The Tree of Life 2011|The Master 2012|The Banshees of Inisherin 2022|\
    The Elephant Man 1980|Never Look Away 2018|First Cow 2019|\
    Good Night, and Good Luck 2005|The Assistant 2019|Alien 1979|\
    The Muppet Christmas Carol 1992|Some Like It Hot 1959|\
    2001: A Space Odyssey 1968|Ratatouille 2007|The Third Man 1949|Jaws 1975|\
    It's a Wonderful Life 1946|Mad Max: Fury Road 2015|Coraline 2009|\
    Vertigo 1958|Interstellar 2014|Groundhog Day 1993|Blade Runner 1982|\
    Klaus 2019|Hot Fuzz 2007|Lawrence of Arabia 1962|Local Hero 1983|\
    Heat 1995|WALL·E 2008|Psycho 1960|Back to the Future 1985|\
    Rear Window 1954|Knives Out 2019|Up 2009|Goodfellas 1990|\
    The Nightmare Before Christmas 1993|Trainspotting 1996|\
    North by Northwest 1959|The Matrix 1999|The Big Lebowski 1998|\
    Gremlins 1984|Taxi Driver 1976|Inception 2010|Life of Brian 1979|\
    Gravity 2013|Shaun of the Dead 2004|The Thing 1982|Withnail and I 1987|\
    Memento 2000|Fargo 1996|Die Hard 1988|Zodiac 2007|Drive 2011|\
    Singin' in the Rain 1952|The Shining 1980|Dark 2017|Shaun the Sheep 2007|\
    Hilda 2018";

/// Those of them that are series.
const SERIES: [&str; 3] = ["Dark", "Shaun the Sheep", "Hilda"];
/// The number of the first one, for its poster as well.
const FIRST: u128 = 600;

/// Where a title of a provider stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stands {
    /// A library has it, and this server has no file of its own for it.
    In,
    /// The same with a file of its own.
    Beside,
    /// It is in another language than the rules take.
    Out,
    /// Nobody knows which title it is.
    Unclear,
    /// Somebody has left it out.
    LeftOut,
}

/// A title.
#[derive(Debug, Clone, Copy)]
pub(super) struct Known {
    pub(super) number: u128,
    pub(super) name: &'static str,
    pub(super) year: i32,
    /// Two small letters, and where it stands, if the provider offers it.
    pub(super) offered: Option<(&'static str, Stands)>,
}

static ALL: LazyLock<Vec<Known>> = LazyLock::new(|| {
    let offered = OFFERED.split('|').map(|one| {
        let (title, how) = one.rsplit_once(' ').expect("a language");
        let (language, mark) = how.split_at(2);
        let stands = match mark {
            "+" => Stands::In,
            "*" => Stands::Beside,
            "-" => Stands::Out,
            "?" => Stands::Unclear,
            _ => Stands::LeftOut,
        };
        (title, Some((language, stands)))
    });
    let all = offered.chain(OTHERS.split('|').map(|one| (one, None)));
    let all = all.enumerate().map(|(at, (title, offered))| {
        let (name, year) = title.rsplit_once(' ').expect("a year");
        Known {
            number: FIRST + at as u128,
            name,
            year: year.parse().expect("a number"),
            offered,
        }
    });
    all.collect()
});

/// Everything that the provider offers in 4K, the newest first.
pub(super) fn offered() -> impl Iterator<Item = &'static Known> {
    ALL.iter().filter(|one| one.offered.is_some())
}

/// The title with this name.
pub(super) fn known(name: &str) -> &'static Known {
    let one = ALL.iter().find(|one| one.name == name);
    one.unwrap_or_else(|| panic!("{name} is no title of the samples"))
}

/// Those with these names.
pub(super) fn titles(names: &[&str]) -> Vec<Title> {
    names.iter().map(|name| known(name).title()).collect()
}

impl Known {
    pub(super) fn is_series(&self) -> bool {
        SERIES.contains(&self.name)
    }

    /// As a library has it.
    pub(super) fn title(&self) -> Title {
        Title {
            id: Some(Uuid::from_u128(self.number)),
            series: self.is_series(),
            title: self.name.into(),
            listed: None,
            year: Some(self.year),
            poster: Some(poster(self.number)),
        }
    }
}
