use laravel::model::{create, model};
use laravel::time::Timestamp;

/// How many runs each project keeps.
const KEEP: u64 = 100;

/// One tinker run, for the history.
#[model]
pub struct Run {
    pub id: i64,
    pub project_id: i64,
    pub code: String,
    pub ok: bool,
    pub duration_ms: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Run {
    pub async fn record(
        project_id: i64,
        code: String,
        ok: bool,
        duration_ms: i64,
    ) -> laravel::Result<()> {
        create!(Run {
            project_id,
            code,
            ok,
            duration_ms
        })
        .await?;

        let oldest_kept = Self::query()
            .filter(Self::project_id.eq(project_id))
            .order_by(Self::id.desc())
            .offset(KEEP - 1)
            .limit(1)
            .first()
            .await?;
        if let Some(run) = oldest_kept {
            Self::query()
                .filter(Self::project_id.eq(project_id))
                .filter(Self::id.lt(run.id))
                .delete()
                .await?;
        }

        Ok(())
    }

    pub async fn history(project_id: i64) -> laravel::Result<Vec<Self>> {
        Self::query()
            .filter(Self::project_id.eq(project_id))
            .order_by(Self::id.desc())
            .get()
            .await
    }

    pub async fn clear(project_id: i64) -> laravel::Result<()> {
        Self::query()
            .filter(Self::project_id.eq(project_id))
            .delete()
            .await?;

        Ok(())
    }
}
