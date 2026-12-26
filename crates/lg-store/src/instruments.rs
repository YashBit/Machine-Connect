//! The instruments Liquid Gate lists (BUILD_README §4): shared reference data, written
//! only by an operator's command.

use sqlx::PgConnection;

use crate::StoreError;
use crate::ids::InstrumentId;

/// An instrument as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instrument {
    /// Its row.
    pub id: InstrumentId,
    /// What budgets and people call it: `CC`.
    pub symbol: String,
    /// Who administers it on the ledger (Canton: the DSO, for Canton Coin).
    pub admin: String,
    /// Its id under that admin: `Amulet`, for Canton Coin.
    pub ledger_id: String,
    /// How many decimals its amounts have.
    pub decimals: u8,
}

/// Lists a Canton instrument, or finds it already listed. Refused by
/// [`crate::constraint::INSTRUMENT_SYMBOL`] when `symbol` already names another one.
pub async fn list_canton(
    conn: &mut PgConnection,
    symbol: &str,
    admin: &str,
    ledger_id: &str,
    decimals: u8,
) -> Result<InstrumentId, StoreError> {
    let inserted = sqlx::query_scalar!(
        "INSERT INTO instruments (rail, symbol, admin, ledger_id, decimals)
         VALUES ('canton', $1, $2, $3, $4)
         ON CONFLICT ON CONSTRAINT instruments_ledger_ref DO NOTHING
         RETURNING id",
        symbol,
        admin,
        ledger_id,
        i16::from(decimals),
    )
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = inserted {
        return Ok(InstrumentId(id));
    }
    let id = sqlx::query_scalar!(
        "SELECT id FROM instruments WHERE rail = 'canton' AND admin = $1 AND ledger_id = $2",
        admin,
        ledger_id,
    )
    .fetch_one(conn)
    .await?;
    Ok(InstrumentId(id))
}

/// The Canton instrument called `symbol`, if we list it.
pub async fn by_symbol(
    conn: &mut PgConnection,
    symbol: &str,
) -> Result<Option<Instrument>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT id, symbol, admin AS "admin!", ledger_id, decimals FROM instruments
           WHERE rail = 'canton' AND symbol = $1"#,
        symbol,
    )
    .fetch_optional(conn)
    .await?;
    row.map(|row| {
        Ok(Instrument {
            id: InstrumentId(row.id),
            symbol: row.symbol,
            admin: row.admin,
            ledger_id: row.ledger_id,
            decimals: decimals(row.decimals)?,
        })
    })
    .transpose()
}

/// Decimals as the schema holds them: 0 to 18.
pub(crate) fn decimals(value: i16) -> Result<u8, StoreError> {
    u8::try_from(value)
        .map_err(|_| StoreError::Other(format!("instrument decimals {value} out of range")))
}
