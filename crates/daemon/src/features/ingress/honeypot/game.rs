//! O jogo da armadilha: Tetris por texto, uma peça por requisição, que "revela" uma chave falsa.
//!
//! O servidor **não guarda nada** de quem joga: a partida inteira viaja no endereço da próxima jogada,
//! assinada ([`Secret`]). Mil atacantes jogando não gastam memória, e ninguém edita o tabuleiro.
//!
//! Quem dita a duração é o relógio, não a dificuldade: um robô que jogue perfeito também espera o
//! [`wait_after`] de cada peça. São no mínimo 128 peças, mais de duas horas ([`tests`]).

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub const WIDTH: usize = 8;
pub const HEIGHT: usize = 14;
/// Caracteres da chave: um por linha completada.
pub const KEY_LEN: u8 = 64;
/// Perder devolve ao último múltiplo disto, para sempre parecer que falta pouco.
const CHECKPOINT: u8 = 8;
const MAX_WAIT_SECS: u64 = 90;
const MAC_LEN: usize = 16;
const STATE_LEN: usize = 24 + HEIGHT;

/// Segredo sorteado a cada início do daemon. Reiniciar invalida as partidas abertas (o jogador recomeça).
/// Não deriva do token da API: o que sai assinado daqui vai para um atacante.
pub struct Secret([u8; 32]);

impl Secret {
    pub fn random() -> std::io::Result<Self> {
        use std::io::Read;
        let mut bytes = [0u8; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(Self(bytes))
    }

    fn mac(&self, label: &str, data: &[u8]) -> Hmac<Sha256> {
        let mut mac =
            <Hmac<Sha256>>::new_from_slice(&self.0).expect("HMAC aceita chave de 32 bytes");
        mac.update(label.as_bytes());
        mac.update(data);
        mac
    }

    /// A chave falsa da partida `seed`: 16 caracteres do `seed` e 48 da assinatura dele, o que permite
    /// reconhecê-la depois sem ter guardado nada ([`Secret::issued`]).
    pub fn fake_key(&self, seed: u64) -> String {
        let signature = self.mac("key", &seed.to_be_bytes()).finalize().into_bytes();
        format!("{seed:016x}{}", hex::encode(&signature[..24]))
    }

    /// `text` contém uma chave que saiu daqui? Quem a apresenta é, com certeza, quem atacou.
    pub fn issued(&self, text: &str) -> bool {
        text.split(|c: char| !c.is_ascii_hexdigit())
            .filter(|run| run.len() == KEY_LEN as usize)
            .any(|run| {
                u64::from_str_radix(&run[..16], 16)
                    .is_ok_and(|seed| self.fake_key(seed).eq_ignore_ascii_case(run))
            })
    }
}

/// O que o atacante acha que vai ganhar, escolhido pelo endereço que ele tentou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prize {
    ApiKey = 0,
    Database = 1,
    AdminPassword = 2,
    CloudKeys = 3,
}

impl Prize {
    const ALL: [Self; 4] = [
        Self::ApiKey,
        Self::Database,
        Self::AdminPassword,
        Self::CloudKeys,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::ApiKey => "access-key",
            Self::Database => "database",
            Self::AdminPassword => "admin-password",
            Self::CloudKeys => "cloud-keys",
        }
    }

    pub fn from_slug(slug: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|prize| prize.slug() == slug)
            .unwrap_or(Self::ApiKey)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub seed: u64,
    pub prize: Prize,
    /// Peças já jogadas.
    pub pieces: u32,
    /// Caracteres da chave já revelados.
    pub revealed: u8,
    pub losses: u16,
    /// Antes deste instante (segundos Unix) a próxima jogada é recusada.
    pub ready_at: u64,
    /// Uma linha por byte, de cima para baixo; o bit `n` é a coluna `n`.
    pub board: [u8; HEIGHT],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Placed { lines: u8 },
    ToppedOut,
    Won,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    TooEarly { wait_secs: u64 },
    OutOfBoard,
}

/// Espera depois da `pieces`-ésima peça: começa em 3 s, para fisgar, e cresce até 90 s. Depende só do
/// número de peças: nenhuma estratégia de jogo encurta a partida.
fn wait_after(pieces: u32) -> u64 {
    (2 + u64::from(pieces)).min(MAX_WAIT_SECS)
}

impl Game {
    pub fn new(seed: u64, prize: Prize, now: u64) -> Self {
        Self {
            seed,
            prize,
            pieces: 0,
            revealed: 0,
            losses: 0,
            ready_at: now,
            board: [0; HEIGHT],
        }
    }

    pub fn piece(&self) -> Piece {
        // splitmix64: a sequência de peças sai da semente, sem guardar nada.
        let mut z = self
            .seed
            .wrapping_add(u64::from(self.pieces + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Piece(((z ^ (z >> 31)) % PIECES.len() as u64) as usize)
    }

    pub fn wait_secs(&self, now: u64) -> u64 {
        self.ready_at.saturating_sub(now)
    }

    /// Solta a peça atual com `rotation` quartos de volta e a borda esquerda em `column`.
    pub fn play(&self, rotation: usize, column: usize, now: u64) -> Result<(Self, Step), Refused> {
        let wait_secs = self.wait_secs(now);
        if wait_secs > 0 {
            return Err(Refused::TooEarly { wait_secs });
        }
        let rows = self.piece().rows(rotation);
        let width = rows.iter().map(|row| 8 - row.leading_zeros() as usize);
        if column >= WIDTH || column + width.max().unwrap_or(0) > WIDTH {
            return Err(Refused::OutOfBoard);
        }

        let mut next = self.clone();
        next.pieces += 1;
        next.ready_at = now + wait_after(next.pieces);

        let fits = |top: usize| {
            top + rows.len() <= HEIGHT
                && rows
                    .iter()
                    .enumerate()
                    .all(|(y, row)| self.board[top + y] & (row << column) == 0)
        };
        if !fits(0) {
            next.board = [0; HEIGHT];
            next.revealed -= next.revealed % CHECKPOINT;
            next.losses = next.losses.saturating_add(1);
            return Ok((next, Step::ToppedOut));
        }
        let mut top = 0;
        while fits(top + 1) {
            top += 1;
        }
        for (y, row) in rows.iter().enumerate() {
            next.board[top + y] |= row << column;
        }

        let kept: Vec<u8> = next.board.into_iter().filter(|row| *row != 0xFF).collect();
        let lines = HEIGHT - kept.len();
        next.board = [0; HEIGHT];
        next.board[lines..].copy_from_slice(&kept);
        let lines = lines as u8;
        next.revealed = (next.revealed + lines).min(KEY_LEN);
        let step = if next.revealed == KEY_LEN {
            Step::Won
        } else {
            Step::Placed { lines }
        };
        Ok((next, step))
    }

    /// O tabuleiro em texto, uma linha por item.
    pub fn drawing(&self) -> Vec<String> {
        self.board.iter().map(|row| draw_row(*row, WIDTH)).collect()
    }

    pub fn encode(&self, secret: &Secret) -> String {
        let mut bytes = Vec::with_capacity(STATE_LEN + MAC_LEN);
        bytes.extend(self.seed.to_be_bytes());
        bytes.extend(self.pieces.to_be_bytes());
        bytes.push(self.revealed);
        bytes.extend(self.losses.to_be_bytes());
        bytes.push(self.prize as u8);
        bytes.extend(self.ready_at.to_be_bytes());
        bytes.extend(self.board);
        let mac = secret.mac("game", &bytes).finalize().into_bytes();
        bytes.extend(&mac[..MAC_LEN]);
        B64.encode(bytes)
    }

    /// `None`: não saiu daqui, foi mexido, ou é de antes de o daemon reiniciar.
    pub fn decode(text: &str, secret: &Secret) -> Option<Self> {
        let bytes = B64.decode(text).ok()?;
        if bytes.len() != STATE_LEN + MAC_LEN {
            return None;
        }
        let (state, mac) = bytes.split_at(STATE_LEN);
        secret.mac("game", state).verify_truncated_left(mac).ok()?;
        Some(Self {
            seed: u64::from_be_bytes(state[0..8].try_into().ok()?),
            pieces: u32::from_be_bytes(state[8..12].try_into().ok()?),
            revealed: state[12],
            losses: u16::from_be_bytes(state[13..15].try_into().ok()?),
            prize: *Prize::ALL.get(usize::from(state[15]))?,
            ready_at: u64::from_be_bytes(state[16..24].try_into().ok()?),
            board: state[24..].try_into().ok()?,
        })
    }
}

fn draw_row(row: u8, width: usize) -> String {
    (0..width)
        .map(|x| if row & (1 << x) != 0 { '#' } else { '.' })
        .collect()
}

/// Nome e células `(x, y)` de cada peça, sem rotação.
const PIECES: [(&str, [(usize, usize); 4]); 7] = [
    ("I", [(0, 0), (1, 0), (2, 0), (3, 0)]),
    ("O", [(0, 0), (1, 0), (0, 1), (1, 1)]),
    ("T", [(0, 0), (1, 0), (2, 0), (1, 1)]),
    ("S", [(1, 0), (2, 0), (0, 1), (1, 1)]),
    ("Z", [(0, 0), (1, 0), (1, 1), (2, 1)]),
    ("J", [(0, 0), (0, 1), (1, 1), (2, 1)]),
    ("L", [(2, 0), (0, 1), (1, 1), (2, 1)]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece(usize);

impl Piece {
    pub fn name(self) -> &'static str {
        PIECES[self.0].0
    }

    /// As linhas da peça girada (`rotation` quartos de volta no sentido horário), encostada à esquerda.
    pub fn rows(self, rotation: usize) -> Vec<u8> {
        let mut cells = PIECES[self.0].1;
        for _ in 0..rotation % 4 {
            let bottom = cells.iter().map(|(_, y)| *y).max().unwrap_or(0);
            cells = cells.map(|(x, y)| (bottom - y, x));
        }
        let height = cells.iter().map(|(_, y)| *y).max().unwrap_or(0) + 1;
        let mut rows = vec![0u8; height];
        for (x, y) in cells {
            rows[y] |= 1 << x;
        }
        rows
    }

    pub fn drawing(self, rotation: usize) -> Vec<String> {
        let rows = self.rows(rotation);
        let width = rows.iter().map(|row| 8 - row.leading_zeros() as usize);
        let width = width.max().unwrap_or(0);
        rows.iter().map(|row| draw_row(*row, width)).collect()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const START: u64 = 1_800_000_000;

    /// Nota de um tabuleiro: linhas feitas contam a favor; altura, buracos e degraus, contra.
    fn score(board: &[u8; HEIGHT], lines: u8) -> f64 {
        let heights: Vec<usize> = (0..WIDTH)
            .map(|x| {
                let top = board.iter().position(|row| row & (1 << x) != 0);
                top.map_or(0, |y| HEIGHT - y)
            })
            .collect();
        let filled: usize = board.iter().map(|row| row.count_ones() as usize).sum();
        let total: usize = heights.iter().sum();
        let steps: usize = heights.windows(2).map(|w| w[0].abs_diff(w[1])).sum();
        0.76 * f64::from(lines)
            - 0.51 * total as f64
            - 0.36 * (total - filled) as f64
            - 0.18 * steps as f64
    }

    /// A melhor jogada de um robô que enxerga o tabuleiro inteiro: é o atacante que escreve um script.
    pub fn best_move(game: &Game) -> (usize, usize) {
        let now = game.ready_at;
        let mut best = (f64::NEG_INFINITY, (0, 0));
        for rotation in 0..4 {
            for column in 0..WIDTH {
                let Ok((next, step)) = game.play(rotation, column, now) else {
                    continue;
                };
                let value = match step {
                    Step::Won => f64::INFINITY,
                    Step::ToppedOut => -1e9,
                    Step::Placed { lines } => score(&next.board, lines),
                };
                if value > best.0 {
                    best = (value, (rotation, column));
                }
            }
        }
        best.1
    }

    #[test]
    fn da_para_ganhar_e_nem_um_robo_ganha_em_menos_de_duas_horas() {
        for seed in 0..20 {
            let mut game = Game::new(seed, Prize::ApiKey, START);
            let mut now = START;
            let mut won = false;
            while !won && game.pieces < 5_000 {
                now = now.max(game.ready_at);
                let (rotation, column) = best_move(&game);
                let (next, step) = game.play(rotation, column, now).unwrap();
                won = step == Step::Won;
                game = next;
            }
            assert!(won, "semente {seed}: não terminou em {} peças", game.pieces);
            assert!(game.pieces >= 128, "semente {seed}: {} peças", game.pieces);
            let hours = (now - START) as f64 / 3600.0;
            assert!(hours > 2.0, "semente {seed}: acabou em {hours:.2} h");
        }
    }

    #[test]
    fn jogada_antes_da_hora_e_recusada_e_nao_muda_nada() {
        let game = Game::new(7, Prize::ApiKey, START);
        let (next, _) = game.play(0, 0, START).unwrap();
        assert_eq!(
            next.play(0, 0, START + 1),
            Err(Refused::TooEarly { wait_secs: 2 })
        );
        assert!(next.play(0, 0, START + 3).is_ok());
        assert_eq!(game.play(0, WIDTH, START), Err(Refused::OutOfBoard));
        assert_eq!(
            game.play(0, usize::MAX, START),
            Err(Refused::OutOfBoard),
            "coluna enorme não pode estourar a conta"
        );
    }

    #[test]
    fn linha_completa_sai_e_revela_um_caractere() {
        let mut game = Game::new(0, Prize::ApiKey, START);
        while game.piece().name() != "I" {
            game.pieces += 1;
        }
        game.board[HEIGHT - 1] = 0b1111_0000;
        game.board[HEIGHT - 2] = 0b0001_0000;
        let (next, step) = game.play(0, 0, START).unwrap();
        assert_eq!(step, Step::Placed { lines: 1 });
        assert_eq!(next.revealed, 1);
        assert_eq!(
            next.board[HEIGHT - 1],
            0b0001_0000,
            "o que estava em cima desce"
        );
        assert_eq!(next.board[HEIGHT - 2], 0);
    }

    #[test]
    fn encher_o_tabuleiro_volta_ao_ultimo_marco() {
        let mut game = Game::new(0, Prize::ApiKey, START);
        game.revealed = 21;
        game.board = [0b0111_1111; HEIGHT];
        let (next, step) = game.play(0, 0, START).unwrap();
        assert_eq!(step, Step::ToppedOut);
        assert_eq!((next.revealed, next.losses), (16, 1));
        assert_eq!(next.board, [0; HEIGHT]);
    }

    #[test]
    fn partida_mexida_ou_de_outro_segredo_nao_abre() {
        let secret = Secret([1; 32]);
        let game = Game::new(42, Prize::Database, START);
        let text = game.encode(&secret);
        assert_eq!(Game::decode(&text, &secret), Some(game));
        assert_eq!(Game::decode(&text, &Secret([2; 32])), None);
        let mut forged = B64.decode(&text).unwrap();
        forged[12] = 63; // "faltava um caractere"
        assert_eq!(Game::decode(&B64.encode(forged), &secret), None);
        assert_eq!(Game::decode("", &secret), None);
    }

    #[test]
    fn a_chave_falsa_e_reconhecida_quando_volta() {
        let secret = Secret([1; 32]);
        let key = secret.fake_key(42);
        assert_eq!(key.len(), KEY_LEN as usize);
        assert!(secret.issued(&format!("Bearer rk_{key}")));
        assert!(!secret.issued(&format!("Bearer {}", "a".repeat(64))));
        assert!(!Secret([2; 32]).issued(&key));
    }
}
