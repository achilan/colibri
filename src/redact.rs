//! Oculta datos delicados antes de que un mensaje llegue a la IA: números de
//! tarjeta, códigos de seguridad, contraseñas y códigos de verificación.
//!
//! Es una red de seguridad por patrones, no una garantía: una contraseña
//! enviada sola, sin ninguna palabra que la delate, no se puede reconocer.
//! Para chats delicados, lo seguro es ocultar el chat entero.

use crate::store::Msg;
use regex::{Captures, Regex};
use std::sync::LazyLock;

pub const CARD: &str = "[tarjeta oculta]";
pub const HIDDEN: &str = "[oculto]";

/// 13 a 19 dígitos, seguidos o separados por espacios o guiones.
static CARD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d(?:[ -]?\d){12,18}\b").unwrap());

/// "CVV 123", "código de seguridad: 1234".
static CVV_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(cvv2?|cvc2?|cvn|c[oó]digo de seguridad|security code)\b([^\d\n]{0,14}?)(\d{3,4})\b").unwrap()
});

/// "la clave del wifi es Perro2024", "contraseña: abc123", "password = x".
static SECRET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(contrase[nñ]as?|claves?|passwords?|passwd|pwd|pass|pin|nip|api[ _-]?key|token|secret[oa]?|usuario y clave)\b((?:\s+[\p{L}\p{N}]+){0,3}?\s*(?::|=|\bes\b|\bis\b|\bson\b|\bser[aá]\b)\s*)(\S{3,})",
    )
    .unwrap()
});

/// "Tu código de WhatsApp es 123-456", "OTP 482913", "código de verificación 9912".
static CODE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(c[oó]digos?|codes?|otp|verificaci[oó]n|verification|token|pin|clave din[aá]mica)\b([^\n\d]{0,40}?)\b(\d{3}[- ]\d{3}|\d{4,8})\b",
    )
    .unwrap()
});

fn luhn(digits: &[u32]) -> bool {
    let mut sum = 0;
    for (i, d) in digits.iter().rev().enumerate() {
        let mut v = *d;
        if i % 2 == 1 {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
    }
    sum % 10 == 0
}

fn looks_like_card(candidate: &str) -> bool {
    let digits: Vec<u32> = candidate.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    // Válida según Luhn, o escrita en grupos como una tarjeta (4-4-4-4, 4-6-5).
    let grouped = candidate.split([' ', '-']).filter(|g| !g.is_empty()).count() >= 3;
    luhn(&digits) || (grouped && (15..=16).contains(&digits.len()))
}

/// Devuelve el texto con los datos delicados sustituidos por marcas.
pub fn redact(text: &str) -> String {
    let out = CARD_RE.replace_all(text, |c: &Captures| {
        if looks_like_card(&c[0]) { CARD.to_string() } else { c[0].to_string() }
    });
    let out = CVV_RE.replace_all(&out, |c: &Captures| format!("{}{}{HIDDEN}", &c[1], &c[2]));
    let out = SECRET_RE.replace_all(&out, |c: &Captures| format!("{}{}{HIDDEN}", &c[1], &c[2]));
    let out = CODE_RE.replace_all(&out, |c: &Captures| format!("{}{}{HIDDEN}", &c[1], &c[2]));
    out.into_owned()
}

/// Aplica el filtro al texto, a la transcripción y a la cita de cada mensaje.
pub fn msgs(mut list: Vec<Msg>) -> Vec<Msg> {
    for m in &mut list {
        if let Some(t) = m.text.as_deref() {
            m.text = Some(redact(t));
        }
        if let Some(t) = m.transcript.as_deref() {
            m.transcript = Some(redact(t));
        }
        if let Some(t) = m.quoted_text.as_deref() {
            m.quoted_text = Some(redact(t));
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oculta_tarjetas() {
        assert_eq!(redact("mi visa es 4111 1111 1111 1111 vence 12/28"), format!("mi visa es {CARD} vence 12/28"));
        assert_eq!(redact("4111111111111111"), CARD);
        assert_eq!(redact("amex 3782-822463-10005 ok"), format!("amex {CARD} ok"));
        // Mal copiada (no pasa Luhn) pero escrita como tarjeta: también.
        assert_eq!(redact("5500 0000 0000 0001"), CARD);
    }

    #[test]
    fn no_confunde_otros_numeros() {
        for ok in ["mi cel es 0991234567", "pedido 20261215 listo", "son 1500 dólares", "cédula 0912345678", "nos vemos a las 10"] {
            assert_eq!(redact(ok), ok, "{ok}");
        }
        // Largo pero ni válido ni agrupado como tarjeta: se deja.
        assert_eq!(redact("guía 1234567890123456"), "guía 1234567890123456");
    }

    #[test]
    fn oculta_cvv_y_claves() {
        assert_eq!(redact("el CVV es 123"), format!("el CVV es {HIDDEN}"));
        assert_eq!(redact("código de seguridad: 4821"), format!("código de seguridad: {HIDDEN}"));
        assert_eq!(redact("la clave del wifi es Perro2024!"), format!("la clave del wifi es {HIDDEN}"));
        assert_eq!(redact("contraseña: abc123 y listo"), format!("contraseña: {HIDDEN} y listo"));
        assert_eq!(redact("Password = S3cr3t0"), format!("Password = {HIDDEN}"));
        assert_eq!(redact("mi pin es 4455"), format!("mi pin es {HIDDEN}"));
    }

    #[test]
    fn oculta_codigos_de_verificacion() {
        assert_eq!(redact("Tu código de WhatsApp es 123-456"), format!("Tu código de WhatsApp es {HIDDEN}"));
        assert_eq!(redact("OTP 482913, no lo compartas"), format!("OTP {HIDDEN}, no lo compartas"));
        assert_eq!(redact("Your verification code: 99120"), format!("Your verification code: {HIDDEN}"));
    }

    #[test]
    fn tambien_filtra_la_cita() {
        let m = Msg {
            pk: 1,
            chat_jid: "a".into(),
            chat_name: "A".into(),
            is_group: false,
            sender: "A".into(),
            from_me: false,
            ts: 0,
            kind: "text".into(),
            text: Some("gracias".into()),
            duration_s: None,
            media_state: None,
            transcript: None,
            edited: false,
            quoted_pk: Some(2),
            quoted_kind: Some("text".into()),
            quoted_text: Some("la clave del wifi es Perro2024!".into()),
            reactions: Vec::new(),
        };
        let out = msgs(vec![m]);
        assert_eq!(out[0].quoted_text.as_deref(), Some(format!("la clave del wifi es {HIDDEN}").as_str()));
    }

    #[test]
    fn deja_en_paz_el_texto_normal() {
        for ok in ["cambié la contraseña ayer", "pásame la clave por favor", "¿mañana a las 9 entonces?", "olvidé mi pin otra vez"] {
            assert_eq!(redact(ok), ok, "{ok}");
        }
    }
}
